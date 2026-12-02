//! The user's own units of the store: the profile state, the avatar, the sticky notes and the saved
//! responses. Each is loaded once at start and read again only when a User broadcast names it. A store
//! that follows a host holds that host's user.

use std::future::Future;

use serde::Serialize;

use hades::enclave::EnclaveBroadcast;
use hades::gate::GateBroadcast;
use hades::user::{
    GetUserPublicIdentityInput, GetUserStateInput, ListSavedResponsesInput, ListStickyNotesInput, ReadLocalAvatarInput,
    SavedResponse, StickyNote, UserBroadcast, UserPublicIdentity, UserState, dispatch_get_user_public_identity,
    dispatch_get_user_state, dispatch_list_saved_responses, dispatch_list_sticky_notes, dispatch_read_local_avatar,
};
use hades::utils::events::YachBroadcast;

use super::host::Reads;
use super::types::Slot;
use super::{Store, StoreChange, Stored};

/// One of the user's units; a change to it is announced as [`StoreChange::User`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UserUnit {
    /// The profile: identity, Bills, unlocked views, first touch and the day briefing.
    State,
    /// The local avatar image.
    Avatar,
    /// The machine-local sticky notes.
    StickyNotes,
    /// The machine-local saved responses.
    SavedResponses,
    /// The public identity others see: built from the profile, root custody and this machine.
    PublicIdentity,
}

/// The local avatar as PNG bytes; `None` when none is set.
pub type Avatar = Option<Vec<u8>>;

#[derive(Default)]
pub(super) struct UserUnits {
    state: Slot<UserState>,
    avatar: Slot<Avatar>,
    sticky_notes: Slot<Vec<StickyNote>>,
    saved_responses: Slot<Vec<SavedResponse>>,
    public_identity: Slot<UserPublicIdentity>,
}

fn state_slot(units: &mut UserUnits) -> &mut Slot<UserState> {
    &mut units.state
}

fn avatar_slot(units: &mut UserUnits) -> &mut Slot<Avatar> {
    &mut units.avatar
}

fn notes_slot(units: &mut UserUnits) -> &mut Slot<Vec<StickyNote>> {
    &mut units.sticky_notes
}

fn responses_slot(units: &mut UserUnits) -> &mut Slot<Vec<SavedResponse>> {
    &mut units.saved_responses
}

fn identity_slot(units: &mut UserUnits) -> &mut Slot<UserPublicIdentity> {
    &mut units.public_identity
}

async fn read_identity(reads: Reads) -> Result<UserPublicIdentity, ()> {
    reads
        .user(
            "getUserPublicIdentity",
            GetUserPublicIdentityInput {},
            |requests, input| async move { dispatch_get_user_public_identity(&requests, input).await },
        )
        .await
        .map(|output| output.identity)
        .map_err(|_| ())
}

async fn read_state(reads: Reads) -> Result<UserState, ()> {
    reads
        .user("getUserState", GetUserStateInput {}, |requests, input| async move {
            dispatch_get_user_state(&requests, input).await
        })
        .await
        .map(|output| output.state)
        .map_err(|_| ())
}

async fn read_avatar(reads: Reads) -> Result<Avatar, ()> {
    reads
        .user(
            "readLocalAvatar",
            ReadLocalAvatarInput {},
            |requests, input| async move { dispatch_read_local_avatar(&requests, input).await },
        )
        .await
        .map(|output| output.png)
        .map_err(|_| ())
}

async fn read_notes(reads: Reads) -> Result<Vec<StickyNote>, ()> {
    reads
        .user(
            "listStickyNotes",
            ListStickyNotesInput {},
            |requests, input| async move { dispatch_list_sticky_notes(&requests, input).await },
        )
        .await
        .map(|output| output.notes)
        .map_err(|_| ())
}

async fn read_responses(reads: Reads) -> Result<Vec<SavedResponse>, ()> {
    reads
        .user(
            "listSavedResponses",
            ListSavedResponsesInput {},
            |requests, input| async move { dispatch_list_saved_responses(&requests, input).await },
        )
        .await
        .map(|output| output.responses)
        .map_err(|_| ())
}

impl Store {
    /// The profile; `None` until the first read finishes.
    pub fn user_state(&self) -> Option<Stored<UserState>> {
        self.state().user.state.value.clone()
    }

    /// The local avatar; `None` until the first read finishes.
    pub fn avatar(&self) -> Option<Stored<Avatar>> {
        self.state().user.avatar.value.clone()
    }

    /// The sticky notes; `None` until the first read finishes.
    pub fn sticky_notes(&self) -> Option<Stored<Vec<StickyNote>>> {
        self.state().user.sticky_notes.value.clone()
    }

    /// The saved responses; `None` until the first read finishes.
    pub fn saved_responses(&self) -> Option<Stored<Vec<SavedResponse>>> {
        self.state().user.saved_responses.value.clone()
    }

    /// The public identity; `None` until the first read finishes.
    pub fn public_identity(&self) -> Option<Stored<UserPublicIdentity>> {
        self.state().user.public_identity.value.clone()
    }

    /// Asks for one user unit again, such as after a failed first read.
    pub fn refresh_user(&self, unit: UserUnit) {
        match unit {
            UserUnit::State => self.read_user(unit, state_slot, read_state),
            UserUnit::Avatar => self.read_user(unit, avatar_slot, read_avatar),
            UserUnit::StickyNotes => self.read_user(unit, notes_slot, read_notes),
            UserUnit::SavedResponses => self.read_user(unit, responses_slot, read_responses),
            UserUnit::PublicIdentity => self.read_user(unit, identity_slot, read_identity),
        }
    }

    /// Reads every user unit.
    pub(super) fn load_user(&self) {
        for unit in [
            UserUnit::State,
            UserUnit::Avatar,
            UserUnit::StickyNotes,
            UserUnit::SavedResponses,
            UserUnit::PublicIdentity,
        ] {
            self.refresh_user(unit);
        }
    }

    /// Re-reads the user units a broadcast names. A gate decision can earn a Bill, so it re-reads the profile.
    pub(super) fn apply_user(&self, event: &YachBroadcast) {
        match event {
            YachBroadcast::User(UserBroadcast::StateChanged | UserBroadcast::UnlockChanged { .. }) => {
                self.refresh_user(UserUnit::State);
                self.refresh_user(UserUnit::Avatar);
                self.refresh_user(UserUnit::PublicIdentity);
            }
            // The public identity also carries root custody and this machine's status.
            YachBroadcast::Enclave(EnclaveBroadcast::RootStateChanged { .. }) | YachBroadcast::Machine(_) => {
                self.refresh_user(UserUnit::PublicIdentity);
            }
            YachBroadcast::User(UserBroadcast::StickyNotesChanged) => self.refresh_user(UserUnit::StickyNotes),
            YachBroadcast::User(UserBroadcast::SavedResponsesChanged) => self.refresh_user(UserUnit::SavedResponses),
            YachBroadcast::Gate(GateBroadcast::DecisionRecorded { .. }) => self.refresh_user(UserUnit::State),
            _ => {}
        }
    }

    /// Reads one user unit, with one read in flight; a unit mid-read is read once more after it finishes.
    fn read_user<T, Fut>(&self, unit: UserUnit, slot: fn(&mut UserUnits) -> &mut Slot<T>, read: fn(Reads) -> Fut)
    where
        T: Serialize + Send + Sync + 'static,
        Fut: Future<Output = Result<T, ()>> + Send + 'static,
    {
        {
            let mut state = self.state();
            let slot = slot(&mut state.user);
            if slot.reading {
                slot.dirty = true;
                return;
            }
            slot.reading = true;
        }
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            loop {
                let result = read(store.inner.reads.clone()).await;
                let (again, changed) = {
                    let mut state = store.state();
                    let slot = slot(&mut state.user);
                    let changed = slot.store(result);
                    let again = std::mem::take(&mut slot.dirty);
                    slot.reading = again;
                    (again, changed)
                };
                if changed {
                    store.announce(StoreChange::User(unit));
                }
                if !again {
                    break;
                }
            }
        });
    }
}
