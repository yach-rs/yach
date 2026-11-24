use gpui::{Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{
    BundlePinState, DocumentSummary, DocumentsBroadcast, GetTicketBundleInput, GetTicketDocumentInput,
    ReadTicketDocumentVersionsInput, StageFiling, TicketBundle, WriteOutcome, dispatch_get_ticket_bundle,
    dispatch_get_ticket_document, dispatch_read_ticket_document_versions,
};
use hades::ticket::TicketId;
use hades::utils::events::YachBroadcast;

use super::context_reader::Reader;
use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::ticket as labels;

pub(super) enum ContextEvent {
    Ask(String),
    OpenPage,
}

enum Load {
    Loading,
    Failed,
    Ready(TicketBundle),
}

pub(super) struct ContextWall {
    ticket_id: TicketId,
    domains: DomainServices,
    load: Load,
    generation: u64,
    reader_generation: u64,
    reader: Option<Reader>,
    expanded: Option<hades::documents::DocumentId>,
    flyover: bool,
    breakdown: bool,
    _watch: Task<()>,
}

impl EventEmitter<ContextEvent> for ContextWall {}

impl ContextWall {
    pub(super) fn new(ticket_id: TicketId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut events = domains.subscribe();
        let watched = ticket_id.clone();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                let refresh = match events.recv().await {
                    Ok(YachBroadcast::Documents(DocumentsBroadcast::DocumentsChanged { ticket_id })) => {
                        ticket_id == watched
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => false,
                };
                if refresh
                    && weak
                        .update(cx, |view: &mut Self, cx| view.refresh(cx))
                        .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            ticket_id,
            domains,
            load: Load::Loading,
            generation: 0,
            reader_generation: 0,
            reader: None,
            expanded: None,
            flyover: false,
            breakdown: false,
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(super) fn set_flyover(&mut self, cx: &mut Context<Self>) {
        self.flyover = true;
        cx.notify();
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
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let task = self.domains.runtime.spawn(async move {
            let document = dispatch_get_ticket_document(
                &requests,
                GetTicketDocumentInput {
                    ticket_id: ticket_id.clone(),
                    document_id: id,
                },
            )
            .await;
            let snapshots = dispatch_read_ticket_document_versions(
                &requests,
                ReadTicketDocumentVersionsInput {
                    ticket_id,
                    document_id: id,
                    version,
                    compare_with,
                },
            )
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
                        reader.document = Some(document.document);
                        reader.snapshot = Some(snapshots.version);
                        reader.comparison = snapshots.compare_with;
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
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_get_ticket_bundle(&requests, GetTicketBundleInput { ticket_id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.load = match result {
                    Ok(Ok(output)) => Load::Ready(output.bundle),
                    _ => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn render_reader(&self, bundle: &TicketBundle, cx: &mut Context<Self>) -> gpui::Div {
        let Some(reader) = &self.reader else { return div() };
        let mut view = div().w_full().min_w_0().flex().flex_col().gap_3().child(
            Button::new("bundle-back")
                .label(labels::BUNDLE_BACK)
                .ghost()
                .on_click(cx.listener(|view, _, _, cx| {
                    view.reader = None;
                    cx.notify();
                })),
        );
        let mut slots = div().w_full().flex().flex_wrap().gap_2();
        for slot in &bundle.slots {
            for document in &slot.documents {
                if document.document_id == reader.id() {
                    continue;
                }
                let document = document.clone();
                slots = slots.child(
                    Button::new(document.document_id.0.to_string())
                        .label(document.title.clone())
                        .outline()
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| view.open_document(document.clone(), cx))),
                );
            }
        }
        view = view
            .child(slots)
            .child(crate::application::theme::section_heading(reader.summary.title.clone()));
        if reader.failed {
            return view.child(labels::DOCUMENT_FAILED);
        }
        let Some(document) = &reader.document else {
            return view.child(labels::DOCUMENT_LOADING);
        };
        let mut versions = div().flex().flex_wrap().gap_2();
        for version in &document.versions {
            let number = version.version;
            versions = versions.child(
                Button::new(number.to_string())
                    .label(labels::bundle_version(number))
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(reader) = &mut view.reader {
                            if reader.compare.is_some() && number != reader.version {
                                reader.compare = Some(number);
                            } else {
                                reader.version = number;
                                reader.compare = None;
                            }
                        }
                        view.read_version(cx);
                    })),
            );
        }
        if document.versions.len() > 1 {
            versions = versions.child(
                Button::new("document-compare")
                    .label(labels::DOCUMENT_COMPARE)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| {
                        if let Some(reader) = &mut view.reader {
                            reader.compare = reader.document.as_ref().and_then(|document| {
                                document
                                    .versions
                                    .iter()
                                    .find(|v| v.version != reader.version)
                                    .map(|v| v.version)
                            });
                        }
                        view.read_version(cx);
                    })),
            );
        }
        let meta = document
            .versions
            .iter()
            .find(|version| version.version == reader.version);
        let location = match document.filing_location {
            StageFiling::WithTicket => labels::DOCUMENT_WITH_TICKET,
            StageFiling::InProjectDocs => labels::DOCUMENT_IN_PROJECT,
        };
        view = view.child(versions).child(location);
        if document.filing_location == StageFiling::InProjectDocs {
            view = view.child(
                document
                    .vault_backend_id
                    .clone()
                    .unwrap_or_else(|| labels::DOCUMENT_PATH_UNAVAILABLE.to_owned()),
            );
        }
        if let Some(meta) = meta {
            view = view
                .child(labels::bundle_filing(
                    &meta.filer_agent,
                    &meta.filer_provider,
                    meta.created_at,
                ))
                .child(labels::bundle_estimate(meta.size_estimate));
        }
        if let Some(revision) = document.last_project_revision {
            view = view.child(labels::document_project_revision(revision));
        }
        view = match &document.write_outcome {
            WriteOutcome::None => view,
            WriteOutcome::Succeeded => view.child(labels::DOCUMENT_WRITE_SUCCEEDED),
            WriteOutcome::Failed {
                error: Some(error),
                at: Some(at),
            } => view.child(labels::document_write_failure(error, *at)),
            WriteOutcome::Failed { .. } => view.child(labels::DOCUMENT_WRITE_FAILED),
        };
        let title = reader.summary.title.clone();
        view = view.child(
            Button::new("document-ask-sonya")
                .label(labels::DOCUMENT_ASK_SONYA)
                .outline()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ContextEvent::Ask(labels::document_ask(&title))))),
        );
        if let Some(snapshot) = &reader.snapshot {
            view = view
                .child(labels::bundle_version(snapshot.version))
                .child(snapshot.content.clone());
        } else {
            view = view.child(labels::DOCUMENT_LOADING);
        }
        if let Some(snapshot) = &reader.comparison {
            view = view
                .child(labels::bundle_version(snapshot.version))
                .child(snapshot.content.clone());
        }
        view
    }
}

impl Render for ContextWall {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().w_full().flex().flex_col().gap_3();
        let bundle = match &self.load {
            Load::Loading => return root.child(labels::BUNDLE_LOADING),
            Load::Failed => return root.child(labels::BUNDLE_FAILED),
            Load::Ready(bundle) => bundle,
        };
        match bundle.pin_state {
            BundlePinState::Unattached => {
                return root
                    .child(labels::BUNDLE_UNATTACHED)
                    .child(labels::BUNDLE_SCHEMA_POINTER);
            }
            BundlePinState::Unavailable => return root.child(labels::BUNDLE_UNAVAILABLE),
            BundlePinState::Pinned => {}
        }
        if self.reader.is_some() && !self.flyover {
            return self.render_reader(bundle, cx);
        }
        let mut breakdown = Vec::new();
        for slot in &bundle.slots {
            for document in &slot.documents {
                breakdown.push(labels::document_breakdown(
                    &slot.slot.kind,
                    &document.title,
                    document.size_estimate,
                ));
            }
        }
        for document in &bundle.other {
            breakdown.push(labels::document_breakdown(
                labels::BUNDLE_OTHER,
                &document.title,
                document.size_estimate,
            ));
        }
        let tip = breakdown.join("\n");
        root = root.child(
            div().flex().gap_3().child(labels::BUNDLE_TITLE).child(
                Button::new("bundle-breakdown")
                    .label(labels::bundle_estimate(bundle.estimated_total))
                    .ghost()
                    .tooltip(tip)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.breakdown = !view.breakdown;
                        cx.notify();
                    })),
            ),
        );
        if self.breakdown {
            for item in breakdown {
                root = root.child(item);
            }
        }
        for slot in &bundle.slots {
            let mut tile = div()
                .border_1()
                .border_color(cx.theme().border)
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(slot.slot.kind.clone());
            if slot.documents.is_empty() {
                tile = tile.border_dashed().child(slot.slot.description.clone());
            }
            for document in &slot.documents {
                let selected = document.clone();
                let id = document.document_id;
                let flyover = self.flyover;
                tile = tile
                    .child(
                        Button::new(id.0.to_string())
                            .label(document.title.clone())
                            .outline()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if flyover {
                                    view.expanded = if view.expanded == Some(id) { None } else { Some(id) };
                                    cx.notify();
                                } else {
                                    view.open_document(selected.clone(), cx);
                                }
                            })),
                    )
                    .child(labels::bundle_version(document.current_version))
                    .child(labels::bundle_filing(
                        &document.filer_agent,
                        &document.filer_provider,
                        document.updated_at,
                    ))
                    .child(labels::bundle_estimate(document.size_estimate));
                if !self.flyover || self.expanded == Some(id) {
                    tile = tile.child(document.excerpt.clone());
                }
                if self.flyover && self.expanded == Some(id) {
                    tile = tile
                        .child(
                            Button::new("document-open-page")
                                .label(labels::DOCUMENT_READ_PAGE)
                                .ghost()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ContextEvent::OpenPage))),
                        )
                        .child(
                            Button::new("document-compare-page")
                                .label(labels::DOCUMENT_COMPARE)
                                .ghost()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ContextEvent::OpenPage))),
                        );
                }
            }
            root = root.child(tile);
        }
        if !bundle.other.is_empty() {
            root = root.child(labels::BUNDLE_OTHER);
            for document in &bundle.other {
                let selected = document.clone();
                let id = document.document_id;
                let flyover = self.flyover;
                let mut row = div()
                    .border_1()
                    .border_color(cx.theme().border)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        Button::new(id.0.to_string())
                            .label(document.title.clone())
                            .outline()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if flyover {
                                    view.expanded = if view.expanded == Some(id) { None } else { Some(id) };
                                    cx.notify();
                                } else {
                                    view.open_document(selected.clone(), cx);
                                }
                            })),
                    )
                    .child(labels::bundle_version(document.current_version))
                    .child(labels::bundle_filing(
                        &document.filer_agent,
                        &document.filer_provider,
                        document.updated_at,
                    ))
                    .child(labels::bundle_estimate(document.size_estimate));
                if !flyover || self.expanded == Some(id) {
                    row = row.child(document.excerpt.clone());
                }
                if flyover && self.expanded == Some(id) {
                    row = row
                        .child(
                            Button::new("other-document-open-page")
                                .label(labels::DOCUMENT_READ_PAGE)
                                .ghost()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ContextEvent::OpenPage))),
                        )
                        .child(
                            Button::new("other-document-compare-page")
                                .label(labels::DOCUMENT_COMPARE)
                                .ghost()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ContextEvent::OpenPage))),
                        );
                }
                root = root.child(row);
            }
        }
        root
    }
}
