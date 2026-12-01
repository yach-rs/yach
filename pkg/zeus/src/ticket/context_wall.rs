//! The ticket's workbook: on the page, the shared list-and-detail layout with each document rendered beside its
//! list; in the sidebar, one Workbook section of rows that open in the file viewer.

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::ActiveTheme as _;
use hades::documents::{
    BundlePinState, DocumentSummary, GetTicketDocumentInput, ReadTicketDocumentVersionsInput, TicketBundle,
    dispatch_get_ticket_document, dispatch_read_ticket_document_versions,
};
use hades::ticket::TicketId;
use hermes::Scope;

use super::context_reader::Reader;
use crate::application::shell::services::DomainServices;
use crate::components::file_viewer::FileSource;
use crate::components::markdown::markdown;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{RailRow, rail_code_box, rail_empty, rail_section};
use crate::components::task_workbooks::stored_bundle;
use crate::components::{Input, InputEvent, InputState, library};
use crate::labels::ticket as labels;

pub(super) enum ContextEvent {
    /// Opens a document in the shared file viewer.
    OpenFile(FileSource),
}

enum Load {
    Loading,
    Failed,
    Ready(TicketBundle),
}

/// One document as the list shows it: the slot it fills (or none for one outside every slot) and its summary.
struct Listed<'a> {
    kind: Option<&'a str>,
    summary: &'a DocumentSummary,
}

impl Listed<'_> {
    /// A slot's single document goes by the slot's name; anything else by its own title.
    fn name(&self, alone: bool) -> String {
        match self.kind {
            Some(kind) if alone => kind.to_owned(),
            _ => self.summary.title.clone(),
        }
    }
}

pub(super) struct ContextWall {
    ticket_id: TicketId,
    domains: DomainServices,
    load: Load,
    generation: u64,
    reader_generation: u64,
    reader: Option<Reader>,
    flyover: bool,
    search: Option<(Entity<InputState>, Subscription)>,
    query: String,
    order: Entity<library::OrderState>,
    _order_watch: Subscription,
    _watch: Option<Subscription>,
}

impl EventEmitter<ContextEvent> for ContextWall {}

impl ContextWall {
    pub(super) fn new(ticket_id: TicketId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        // The store holds the ticket's documents and announces the ticket when they change.
        let watch = ProjectStore::watch_ticket(&ticket_id, cx, |view: &mut Self, cx| view.refresh(cx));
        let order = library::OrderState::persisted(Some(&domains), cx);
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        let mut view = Self {
            order,
            _order_watch: order_watch,
            ticket_id,
            domains,
            load: Load::Loading,
            generation: 0,
            reader_generation: 0,
            reader: None,
            flyover: false,
            search: None,
            query: String::new(),
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(super) fn set_flyover(&mut self, cx: &mut Context<Self>) {
        self.flyover = true;
        cx.notify();
    }

    /// The viewer's source for a document: its current version.
    fn source(&self, summary: &DocumentSummary) -> FileSource {
        FileSource::Document {
            ticket: self.ticket_id.clone(),
            document: summary.document_id,
            version: summary.current_version,
            title: summary.title.clone(),
        }
    }

    fn open_document(&mut self, summary: DocumentSummary, cx: &mut Context<Self>) {
        self.reader = Some(Reader::new(summary));
        self.read_version(cx);
    }

    fn read_version(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = &mut self.reader else { return };
        self.reader_generation = self.reader_generation.wrapping_add(1);
        reader.generation = self.reader_generation;
        let generation = self.reader_generation;
        let id = reader.id();
        let version = reader.version;
        let compare_with = reader.compare;
        reader.snapshot = None;
        reader.comparison = None;
        reader.failed = false;
        let store = self.domains.store.clone();
        let ticket_id = self.ticket_id.clone();
        let task = self.domains.runtime.spawn(async move {
            // One held answer per document, and one per pair of versions read from it.
            let document_key = id.0.to_string();
            let mut versions_key = document_key.clone();
            for part in [Some(version), compare_with] {
                versions_key.push('/');
                if let Some(part) = part {
                    versions_key.push_str(&part.to_string());
                }
            }
            let document = store
                .query(Scope::Ticket, &ticket_id.0, &document_key, |requests| {
                    let ticket_id = ticket_id.clone();
                    async move {
                        dispatch_get_ticket_document(
                            &requests,
                            GetTicketDocumentInput {
                                ticket_id,
                                document_id: id,
                            },
                        )
                        .await
                    }
                })
                .await;
            let snapshots = store
                .query(Scope::Ticket, &ticket_id.0, &versions_key, |requests| {
                    let ticket_id = ticket_id.clone();
                    async move {
                        dispatch_read_ticket_document_versions(
                            &requests,
                            ReadTicketDocumentVersionsInput {
                                ticket_id,
                                document_id: id,
                                version,
                                compare_with,
                            },
                        )
                        .await
                    }
                })
                .await;
            (document, snapshots)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                let Some(reader) = &mut view.reader else { return };
                if reader.id() != id || reader.generation != generation {
                    return;
                }
                match result {
                    Ok((Ok(document), Ok(snapshots))) => {
                        reader.document = Some(document.document.clone());
                        reader.snapshot = Some(snapshots.version.clone());
                        reader.comparison = snapshots.compare_with.clone();
                    }
                    _ => reader.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reader.is_some() {
            self.read_version(cx);
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let ticket_id = self.ticket_id.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { stored_bundle(&store, &ticket_id).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.load = match result {
                    Ok(Some(bundle)) => Load::Ready(bundle),
                    _ => Load::Failed,
                };
                // The page opens on the workbook's first document.
                if !view.flyover
                    && view.reader.is_none()
                    && let Load::Ready(bundle) = &view.load
                    && let Some(first) = listed(bundle).first().map(|item| item.summary.clone())
                {
                    view.open_document(first, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Toggles comparing the open version with the one before it.
    fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = &mut self.reader else { return };
        reader.compare = match reader.compare {
            Some(_) => None,
            None => reader.document.as_ref().and_then(|document| {
                document
                    .versions
                    .iter()
                    .map(|version| version.version)
                    .filter(|version| *version < reader.version)
                    .max()
            }),
        };
        self.read_version(cx);
    }

    /// The search field, made the first time the page lays the list out.
    fn search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.search {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::BUNDLE_SEARCH));
        let events = cx.subscribe(&input, |view: &mut Self, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                view.query = input.read(cx).value().trim().to_lowercase();
                cx.notify();
            }
        });
        self.search = Some((input.clone(), events));
        input
    }

    /// The sidebar's Workbook section: one row per document, opening it in the file viewer.
    fn render_rows(&self, bundle: &TicketBundle, cx: &mut Context<Self>) -> Div {
        let items = listed(bundle);
        let mut section = div()
            .flex()
            .flex_col()
            .child(rail_section(labels::bundle_heading(bundle.estimated_total), cx));
        if items.is_empty() {
            return section.child(rail_empty(labels::BUNDLE_NO_MATCH, cx));
        }
        for item in &items {
            let summary = item.summary;
            let source = self.source(summary);
            section = section.child(
                RailRow::new(summary.document_id.0.to_string(), item.name(alone(bundle, item.kind)))
                    .meta(labels::document_card_meta(
                        summary.current_version,
                        &summary.filer_agent,
                        summary.updated_at,
                        summary.size_estimate,
                    ))
                    .opens()
                    .render(cx)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ContextEvent::OpenFile(source.clone())))),
            );
        }
        section
    }

    /// The page's list: a standard card per document matching the search.
    /// The workbook's cards, and the open document's card actions for its header.
    fn render_cards(&self, bundle: &TicketBundle, cx: &mut Context<Self>) -> (Div, Option<library::ItemActions>) {
        let view = cx.weak_entity();
        let mut cards = library::Cards::new("ticket-workbook", &self.order);
        let mut shown = 0_usize;
        for item in listed(bundle) {
            let name = item.name(alone(bundle, item.kind));
            let summary = item.summary;
            if !self.query.is_empty()
                && !name.to_lowercase().contains(&self.query)
                && !summary.title.to_lowercase().contains(&self.query)
            {
                continue;
            }
            shown += 1;
            let chosen = self
                .reader
                .as_ref()
                .is_some_and(|reader| reader.id() == summary.document_id);
            let opened = summary.clone();
            let view = view.clone();
            // Comparing needs the open document's versions, so only the open card offers it.
            let compare = self.reader.as_ref().filter(|_| chosen).and_then(|reader| {
                let comparable = reader
                    .document
                    .as_ref()
                    .is_some_and(|document| document.versions.len() > 1);
                comparable.then_some(if reader.compare.is_some() {
                    labels::DOCUMENT_STOP_COMPARE
                } else {
                    labels::DOCUMENT_COMPARE
                })
            });
            // The library's standard card: name over its subtitle, the date and version pill on the right, then ⋯.
            let uploader = library::pill(summary.filer_agent.clone(), library::PillTone::Cyan, cx);
            let key = summary.document_id.0.to_string();
            // Agents file these documents as versioned records; the ticket's workbook keeps every version.
            let menu = library::CardMenu::new(library::ItemAction::NotOffered, library::ItemAction::NotOffered).more({
                let mut entries = Vec::new();
                if let Some(label) = compare {
                    let target = view.clone();
                    entries.push(library::MenuEntry::new(label, move |_, cx| {
                        let _ = target.update(cx, |view, cx| view.toggle_compare(cx));
                    }));
                }
                entries
            });
            cards.push(
                key.clone(),
                name.clone(),
                library::workshop_card(
                    key,
                    name,
                    labels::bundle_total(summary.size_estimate),
                    chosen,
                    uploader,
                    (
                        library::CardIcon::Glyph(gpui_kit::component::IconName::File),
                        Some(summary.updated_at),
                    ),
                    cx,
                ),
                cx.listener(move |view, _, _, cx| view.open_document(opened.clone(), cx)),
                menu,
            );
        }
        let actions = self
            .reader
            .as_ref()
            .and_then(|reader| cards.actions(&reader.id().0.to_string()));
        let mut list = cards.render(div().flex().flex_col(), cx);
        if shown == 0 {
            list = list.child(library::list_note(labels::BUNDLE_NO_MATCH, cx));
        }
        (list, actions)
    }

    /// The open document's header, from the same values as its card.
    fn reader_header(
        &self,
        bundle: &TicketBundle,
        reader: &Reader,
        actions: library::ItemActions,
        cx: &mut Context<Self>,
    ) -> library::DetailHeader {
        let item = listed(bundle)
            .into_iter()
            .find(|item| item.summary.document_id == reader.id());
        let name = item.as_ref().map_or_else(
            || reader.summary.title.clone(),
            |item| item.name(alone(bundle, item.kind)),
        );
        library::DetailHeader::new(
            library::CardIcon::Glyph(gpui_kit::component::IconName::File),
            name,
            labels::bundle_total(reader.summary.size_estimate),
        )
        .pill(library::pill(
            reader.summary.filer_agent.clone(),
            library::PillTone::Cyan,
            cx,
        ))
        .actions(actions)
    }

    /// The open document: its filing line, then its text as Markdown.
    fn render_reader(&self, bundle: &TicketBundle, reader: &Reader, cx: &mut Context<Self>) -> Div {
        let panel = library::panel();
        let kind = listed(bundle)
            .into_iter()
            .find(|item| item.summary.document_id == reader.id())
            .and_then(|item| item.kind)
            .unwrap_or(labels::BUNDLE_OTHER);
        let meta = reader
            .document
            .as_ref()
            .and_then(|document| {
                document
                    .versions
                    .iter()
                    .find(|version| version.version == reader.version)
            })
            .map(|version| {
                labels::document_meta(
                    kind,
                    version.version,
                    &version.filer_agent,
                    &version.filer_provider,
                    version.created_at,
                )
            });
        let mut panel = panel.children(meta.map(|meta| library::muted(meta, cx)));
        if reader.failed {
            return panel.child(library::muted(labels::DOCUMENT_FAILED, cx));
        }
        let Some(snapshot) = &reader.snapshot else {
            return panel.child(library::muted(labels::DOCUMENT_LOADING, cx));
        };
        let compared = reader.comparison.is_some();
        for (index, shown) in [Some(snapshot), reader.comparison.as_ref()]
            .into_iter()
            .flatten()
            .enumerate()
        {
            if compared {
                panel = panel.child(library::muted(labels::document_version(shown.version), cx));
            }
            panel = panel.child(rail_code_box(
                markdown(("ticket-document", index), shown.content.clone()),
                cx,
            ));
        }
        panel
    }
}

/// Every document in the workbook, slot by slot, then those outside any slot.
fn listed(bundle: &TicketBundle) -> Vec<Listed<'_>> {
    bundle
        .slots
        .iter()
        .flat_map(|slot| {
            slot.documents.iter().map(|summary| Listed {
                kind: Some(slot.slot.kind.as_str()),
                summary,
            })
        })
        .chain(
            bundle
                .other
                .iter()
                .map(|summary| Listed { kind: None, summary }),
        )
        .collect()
}

/// Whether a slot holds one document only, so the document can go by the slot's name.
fn alone(bundle: &TicketBundle, kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| {
        bundle
            .slots
            .iter()
            .find(|slot| slot.slot.kind == kind)
            .is_some_and(|slot| slot.documents.len() == 1)
    })
}

impl Render for ContextWall {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Without a readable workbook the section says why, under its own label in the sidebar.
        let notes = |texts: &[&'static str], cx: &mut Context<Self>| {
            let mut section = div().flex().flex_col();
            if self.flyover {
                section = section.child(rail_section(labels::BUNDLE_TITLE, cx));
            }
            for text in texts {
                section = section.child(if self.flyover {
                    rail_empty(*text, cx)
                } else {
                    library::muted(*text, cx)
                });
            }
            section.into_any_element()
        };
        let bundle = match &self.load {
            Load::Loading => return notes(&[labels::BUNDLE_LOADING], cx),
            Load::Failed => return notes(&[labels::BUNDLE_FAILED], cx),
            Load::Ready(bundle) => bundle,
        };
        match bundle.pin_state {
            BundlePinState::Unattached => {
                return notes(&[labels::BUNDLE_UNATTACHED, labels::BUNDLE_SCHEMA_POINTER], cx);
            }
            BundlePinState::Unavailable => return notes(&[labels::BUNDLE_UNAVAILABLE], cx),
            BundlePinState::Pinned => {}
        }
        let bundle = bundle.clone();
        if self.flyover {
            return self.render_rows(&bundle, cx).into_any_element();
        }
        let search = self.search_input(window, cx);
        let total = div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(labels::bundle_total(bundle.estimated_total));
        let (cards, actions) = self.render_cards(&bundle, cx);
        let cards =
            if bundle.has_gallery
                && let Some(service) = self.domains.documents.clone()
            {
                cards.child(
                    crate::components::workbook_gallery::GalleryReader::new(service, self.domains.runtime.clone())
                        .list(&self.ticket_id, &bundle.gallery, cx),
                )
            } else {
                cards
            };
        let sidebar = library::sidebar_with(
            "ticket-workbook-list",
            labels::BUNDLE_TITLE,
            total,
            Input::new(&search),
            None,
            cards,
            cx,
        );
        let detail = match (&self.reader, actions) {
            (Some(reader), Some(actions)) => library::detail(
                "ticket-document-detail",
                self.reader_header(&bundle, reader, actions, cx),
                self.render_reader(&bundle, reader, cx),
                library::DetailFooter::disabled(),
                cx,
            ),
            _ => library::empty_detail(labels::DOCUMENT_CHOOSE, cx),
        };
        library::frame(sidebar, detail, cx).into_any_element()
    }
}
