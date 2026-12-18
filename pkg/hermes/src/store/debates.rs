//! Operator-backed debate snapshots held by the shared query cache.

use std::collections::HashMap;
use std::sync::Arc;

use corv::{
    DebateError, DebateOperatorRoomView, DebateOperatorService, DebateRoomId, DebateRoomSummary, GetRoomInput,
    ListRoomsInput,
};

use super::{Scope, Store, StoreChange};

const LIST: &str = "debate:rooms";
const ROOM: &str = "debate:room:";

#[derive(Default)]
pub(super) struct Debates {
    source: Option<Arc<dyn DebateOperatorService>>,
    list: bool,
    rooms: HashMap<DebateRoomId, usize>,
    reading: bool,
    dirty: bool,
}

impl Debates {
    fn request(&mut self) -> bool {
        if self.reading {
            self.dirty = true;
            false
        } else {
            self.reading = true;
            true
        }
    }

    fn finish(&mut self) -> bool {
        if self.dirty {
            true
        } else {
            self.reading = false;
            false
        }
    }
}

fn room_key(id: DebateRoomId) -> String {
    [ROOM, &id.0.0.to_string()].concat()
}

/// One surface's ownership of a room snapshot.
struct DebateObservation {
    store: Store,
    room_id: DebateRoomId,
}

impl Drop for DebateObservation {
    fn drop(&mut self) {
        let mut state = self.store.state();
        if let Some(count) = state.debates.rooms.get_mut(&self.room_id) {
            *count -= 1;
            if *count == 0 {
                state.debates.rooms.remove(&self.room_id);
                let key = room_key(self.room_id);
                state
                    .queries
                    .retain(|(_, scope, id, _), _| *scope != Scope::Global || *id != key);
            }
        }
    }
}

impl Store {
    /// Bind the authoritative operator service.
    pub fn bind_debate_source(&self, service: Arc<dyn DebateOperatorService>) {
        self.state().debates.source = Some(service);
        self.refresh_debates();
    }

    /// The last operator room listing, requesting its first read if needed.
    pub fn debate_rooms(&self) -> Option<Arc<Vec<DebateRoomSummary>>> {
        let first = {
            let mut state = self.state();
            let first = !state.debates.list;
            state.debates.list = true;
            first
        };
        if first {
            self.refresh_debates();
        }
        self.held(Scope::Global, LIST, "")
    }

    /// Follow a room until the returned observation is dropped.
    pub fn observe_debate_room(&self, room_id: DebateRoomId) -> impl Drop + use<> {
        let first = {
            let mut state = self.state();
            let count = state.debates.rooms.entry(room_id).or_default();
            *count += 1;
            *count == 1
        };
        if first {
            self.refresh_debates();
        }
        DebateObservation {
            store: self.clone(),
            room_id,
        }
    }

    /// The last operator view for a room, if it is observed.
    pub fn debate_room(&self, room_id: DebateRoomId) -> Option<Arc<DebateOperatorRoomView>> {
        self.held::<Option<DebateOperatorRoomView>>(Scope::Global, &room_key(room_id), "")
            .and_then(|room| room.as_ref().as_ref().map(|room| Arc::new(room.clone())))
    }

    /// Invalidate one room and announce that its held answer may change.
    pub fn invalidate_debate_room(&self, room_id: DebateRoomId) {
        self.invalidate(Scope::Global, &room_key(room_id));
        self.refresh_debates();
    }

    /// Invalidate the room listing and announce that its held answer may change.
    pub fn invalidate_debate_rooms(&self) {
        self.invalidate(Scope::Global, LIST);
        self.refresh_debates();
    }

    /// Invalidate every observed answer after any potentially lossy stream batch.
    pub(crate) fn resnapshot_debates(&self) {
        let (list, rooms) = {
            let state = self.state();
            (
                state.debates.list,
                state.debates.rooms.keys().copied().collect::<Vec<_>>(),
            )
        };
        if list {
            self.invalidate(Scope::Global, LIST);
        }
        for room in rooms {
            self.invalidate(Scope::Global, &room_key(room));
        }
        self.refresh_debates();
    }

    fn refresh_debates(&self) {
        {
            let mut state = self.state();
            if state.debates.source.is_none() || !state.debates.request() {
                return;
            }
        }
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            loop {
                let (source, list, rooms, reread) = {
                    let mut state = store.state();
                    let debates = &mut state.debates;
                    let reread = debates.dirty;
                    debates.dirty = false;
                    (
                        debates.source.clone().expect("bound debate source"),
                        debates.list,
                        debates.rooms.keys().copied().collect::<Vec<_>>(),
                        reread,
                    )
                };
                // An event can precede creation of a query key during the previous pass.
                if reread {
                    let mut state = store.state();
                    if list {
                        Self::mark_queries(&mut state, Scope::Global, Some(LIST));
                    }
                    for room in &rooms {
                        Self::mark_queries(&mut state, Scope::Global, Some(&room_key(*room)));
                    }
                }
                if list {
                    let service = source.clone();
                    let _ = store
                        .query(Scope::Global, LIST, "", |_| async move {
                            service
                                .list_rooms(ListRoomsInput {})
                                .await
                                .map(|output| output.rooms)
                        })
                        .await;
                }
                for room_id in rooms {
                    if !store.state().debates.rooms.contains_key(&room_id) {
                        continue;
                    }
                    let service = source.clone();
                    let _ = store
                        .query(Scope::Global, &room_key(room_id), "", |_| async move {
                            match service.get_room(GetRoomInput { room_id }).await {
                                Ok(output) => Ok(Some(output.room)),
                                Err(DebateError::UnknownRoom) => Ok(None),
                                Err(error) => Err(error),
                            }
                        })
                        .await;
                    let mut state = store.state();
                    if !state.debates.rooms.contains_key(&room_id) {
                        let key = room_key(room_id);
                        state
                            .queries
                            .retain(|(_, scope, id, _), _| *scope != Scope::Global || *id != key);
                    }
                }
                store.announce(StoreChange::All);
                let mut state = store.state();
                if !state.debates.finish() {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;
    use std::sync::{Arc, Mutex};

    use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
    use corv::{DebateRoomChange, DebateRoomId, DebateStreamEvent};
    use tokio::sync::{broadcast, mpsc};

    use super::{Debates, LIST, Scope, room_key};
    use crate::store::builds::LiveLogs;
    use crate::store::host::Reads;
    use crate::store::types::{Inner, State, Store};

    fn store() -> Store {
        let (sender, _bus) = MockBus::new(8);
        Store {
            inner: Arc::new(Inner {
                reads: Reads {
                    requests: BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
                    remote: None,
                },
                events: broadcast::channel(1).1,
                runtime: tokio::runtime::Handle::current(),
                state: Mutex::new(State::default()),
                changes: broadcast::channel(32).0,
                live: LiveLogs::default(),
                recipients: Default::default(),
            }),
        }
    }

    #[tokio::test]
    async fn batch_invalidates_an_observed_room_not_named_by_the_event_and_the_list() {
        let store = store();
        let a = DebateRoomId::new();
        let b = DebateRoomId::new();
        let list_key = (TypeId::of::<u8>(), Scope::Global, LIST.to_owned(), String::new());
        let room_key = (TypeId::of::<u8>(), Scope::Global, room_key(b), String::new());
        {
            let mut state = store.state();
            state.debates.list = true;
            state.debates.rooms.insert(b, 1);
            state.queries.entry(list_key.clone()).or_default();
            state.queries.entry(room_key.clone()).or_default();
        }
        let (sender, receiver) = mpsc::channel(4);
        let task = crate::start_debate_feed(receiver, store.clone(), tokio::runtime::Handle::current());
        sender
            .send(DebateStreamEvent::RoomChanged {
                room_id: a,
                sequence: 1,
                change: DebateRoomChange::Paused,
            })
            .await
            .unwrap();
        drop(sender);
        task.await.unwrap();
        let state = store.state();
        assert!(state.queries[&list_key].stale);
        assert!(state.queries[&room_key].stale);
    }

    #[tokio::test]
    async fn absent_answer_replaces_last_good_but_failure_preserves_it() {
        let store = store();
        let id = DebateRoomId::new();
        let key = room_key(id);
        let read = |result| async move { result };
        assert_eq!(
            *store
                .query(Scope::Global, &key, "", |_| read(Ok::<_, ()>(Some(7))))
                .await
                .unwrap(),
            Some(7)
        );
        store.invalidate(Scope::Global, &key);
        assert_eq!(
            *store
                .query(Scope::Global, &key, "", |_| read(Err::<Option<i32>, _>(())))
                .await
                .unwrap(),
            Some(7)
        );
        store.invalidate(Scope::Global, &key);
        assert_eq!(
            *store
                .query(Scope::Global, &key, "", |_| read(Ok::<_, ()>(None::<i32>)))
                .await
                .unwrap(),
            None
        );
        assert_eq!(*store.held::<Option<i32>>(Scope::Global, &key, "").unwrap(), None);
    }

    #[tokio::test]
    async fn observations_are_independent_and_last_release_evicts_snapshot() {
        let store = store();
        let a = DebateRoomId::new();
        let b = DebateRoomId::new();
        let first = store.observe_debate_room(a);
        let second = store.observe_debate_room(a);
        let other = store.observe_debate_room(b);
        store
            .query(Scope::Global, &room_key(a), "", |_| async { Ok::<_, ()>(5_u8) })
            .await
            .unwrap();
        drop(first);
        assert_eq!(store.state().debates.rooms.get(&a), Some(&1));
        drop(second);
        assert!(!store.state().debates.rooms.contains_key(&a));
        assert!(store.held::<u8>(Scope::Global, &room_key(a), "").is_none());
        assert!(store.state().debates.rooms.contains_key(&b));
        drop(other);
    }

    #[test]
    fn events_during_a_read_coalesce_into_one_further_pass() {
        let mut debates = Debates::default();
        assert!(debates.request());
        assert!(!debates.request());
        assert!(!debates.request());
        assert!(debates.finish());
        debates.dirty = false;
        assert!(!debates.finish());
        assert!(!debates.reading);
    }
}
