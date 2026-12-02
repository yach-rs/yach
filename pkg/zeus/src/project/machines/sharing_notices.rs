use aves::coordination::messages::{ListSharingNoticesInput, dispatch_list_sharing_notices};
use aves::coordination::{SharingDecision, SharingNoticeKey, SharingNoticeRecord, SharingNoticeState, SharingResponse};
use gpui::prelude::*;
use gpui::{Context, Div, EventEmitter, Render, Subscription, Window, div, px};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};

use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::components::Button;
use crate::components::machine_row::stored_anchor;
use crate::components::project_store::ProjectStore;
use crate::labels::profile::sharing_notices as labels;
use crate::labels::project_view;
use hades::project::{
    DismissReceivedStoryNoticeInput, ListReceivedStoryNoticesInput, ListSharingReceiptsInput, ProjectError,
    ReceivedStoryNotice, RespondToSharingInvitationInput, SharingInvitationResponse, SharingReceipt,
    SharingReceiptPhase, SharingReceiptResponseState, dispatch_dismiss_received_story_notice,
    dispatch_list_received_story_notices, dispatch_list_sharing_receipts, dispatch_respond_to_sharing_invitation,
};
use hades::ticket::ProjectId;
use hades::user::{PersonalChainState, ReadPersonalChainStateInput, dispatch_read_personal_chain_state};
use hermes::GlobalUnit;

#[derive(Clone)]
enum Load<T> {
    Loading,
    Ready(T),
    Failed,
}

/// Asks the owner to open the stories received for a project.
pub(crate) struct OpenReceivedStories(pub(crate) ProjectId);

/// Invitations to shared projects and stories shared with the user, shown in Project sharing.
pub(crate) struct SharingNotices {
    domains: DomainServices,
    sharing_notices: SharingNoticesState,
    _watches: [Option<Subscription>; 3],
}

impl EventEmitter<OpenReceivedStories> for SharingNotices {}

#[derive(Clone)]
struct SharingNoticesState {
    notices: Load<Vec<SharingNoticeRecord>>,
    receipts: Load<Vec<SharingReceipt>>,
    stories: Load<Vec<ReceivedStoryNotice>>,
    busy: Option<SharingNoticeKey>,
    failure: Option<SharingActionFailure>,
    generation: u64,
}

#[derive(Clone, Copy)]
enum SharingActionFailure {
    Stale,
    Conflict,
    Other,
}

impl SharingNoticesState {
    fn new() -> Self {
        Self {
            notices: Load::Loading,
            receipts: Load::Loading,
            stories: Load::Loading,
            busy: None,
            failure: None,
            generation: 0,
        }
    }
}

impl SharingNotices {
    pub(super) fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            domains,
            sharing_notices: SharingNoticesState::new(),
            _watches: [GlobalUnit::Enclave, GlobalUnit::PersonalChain, GlobalUnit::Sharing]
                .map(|unit| ProjectStore::watch_global(unit, cx, Self::refresh_sharing_notices)),
        };
        view.refresh_sharing_notices(cx);
        view
    }

    fn refresh_sharing_notices(&mut self, cx: &mut Context<Self>) {
        self.sharing_notices.generation = self.sharing_notices.generation.wrapping_add(1);
        let generation = self.sharing_notices.generation;
        // Keep what is shown until the store answers, so a change never flashes the section back to loading.
        self.sharing_notices.busy = None;
        // Each list is held by the store until the chain, a project or the enclave changes.
        let domains = self.domains.clone();
        let runtime = domains.runtime.clone();
        let store = domains.store.clone();
        let story_task = runtime.spawn(async move {
            store
                .query_global(GlobalUnit::Sharing, "stories", |requests| async move {
                    dispatch_list_received_story_notices(&requests, ListReceivedStoryNoticesInput {}).await
                })
                .await
                .map(|output| output.notices.clone())
        });
        cx.spawn(async move |weak, app| {
            let stories = story_task.await;
            let _ = weak.update(app, |page, cx| {
                if page.sharing_notices.generation == generation {
                    page.sharing_notices.stories = stories
                        .ok()
                        .and_then(Result::ok)
                        .map_or(Load::Failed, Load::Ready);
                    cx.notify();
                }
            });
        })
        .detach();
        let store = domains.store.clone();
        let receipt_task = runtime.spawn(async move {
            store
                .query_global(GlobalUnit::Sharing, "receipts", |requests| async move {
                    dispatch_list_sharing_receipts(&requests, ListSharingReceiptsInput {}).await
                })
                .await
                .map(|result| result.receipts.clone())
        });
        cx.spawn(async move |weak, app| {
            let receipts = receipt_task.await;
            let _ = weak.update(app, |page, cx| {
                if page.sharing_notices.generation != generation {
                    return;
                }
                page.sharing_notices.receipts = receipts
                    .ok()
                    .and_then(Result::ok)
                    .map_or(Load::Failed, Load::Ready);
                cx.notify();
            });
        })
        .detach();
        let target_user = domains
            .store
            .user_state()
            .and_then(Result::ok)
            .and_then(|state| state.public_id);
        let task = runtime.spawn(async move {
            let store = domains.store.clone();
            let chain = store
                .query_global(GlobalUnit::PersonalChain, "state", |requests| async move {
                    dispatch_read_personal_chain_state(&requests, ReadPersonalChainStateInput {}).await
                })
                .await;
            let hosted_domain = match chain.as_deref() {
                Ok(output) => match &output.state {
                    PersonalChainState::Hosted { domain, .. } => Some(*domain),
                    _ => None,
                },
                _ => None,
            };
            let anchor_domain = match hosted_domain {
                Some(domain) => Some(domain),
                None => stored_anchor(&domains).await.ok().map(|(_, domain)| domain),
            };
            let (Some(domain), Some(target_user)) = (anchor_domain, target_user) else {
                return None;
            };
            let key = [
                "notices:",
                &project_view::key_hex(&domain.0),
                ":",
                &project_view::key_hex(&target_user.0),
            ]
            .concat();
            store
                .query_global(GlobalUnit::Sharing, &key, |requests| async move {
                    dispatch_list_sharing_notices(&requests, ListSharingNoticesInput { domain, target_user }).await
                })
                .await
                .ok()
                .map(|result| result.records.clone())
        });
        cx.spawn(async move |weak, app| {
            let notices = task.await;
            let _ = weak.update(app, |page, cx| {
                if page.sharing_notices.generation != generation {
                    return;
                }
                page.sharing_notices.notices = notices.ok().flatten().map_or(Load::Failed, Load::Ready);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn respond_to_sharing_notice(
        &mut self,
        key: SharingNoticeKey,
        revision: u64,
        response: SharingInvitationResponse,
        cx: &mut Context<Self>,
    ) {
        if self.sharing_notices.busy.is_some() {
            return;
        }
        let Ok(expected_revision) = i64::try_from(revision) else {
            self.sharing_notices.failure = Some(SharingActionFailure::Stale);
            cx.notify();
            return;
        };
        self.sharing_notices.busy = Some(key);
        self.sharing_notices.failure = None;
        let generation = self.sharing_notices.generation;
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_respond_to_sharing_invitation(
                &requests,
                RespondToSharingInvitationInput {
                    notice_key: key,
                    expected_revision,
                    response,
                },
            )
            .await
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |page, cx| {
                if page.sharing_notices.generation != generation {
                    return;
                }
                page.sharing_notices.busy = None;
                match result {
                    Ok(Ok(_)) => {
                        page.domains.store.invalidate_global(GlobalUnit::Sharing);
                        page.refresh_sharing_notices(cx);
                    }
                    Ok(Err(ProjectError::StaleSharingResponse)) => {
                        page.sharing_notices.failure = Some(SharingActionFailure::Stale);
                    }
                    Ok(Err(ProjectError::ConflictingSharingResponse)) => {
                        page.sharing_notices.failure = Some(SharingActionFailure::Conflict);
                    }
                    _ => page.sharing_notices.failure = Some(SharingActionFailure::Other),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_sharing_notices(&mut self, cx: &mut Context<Self>) -> Div {
        let mut panel = div().w_full().flex().flex_col().gap(px(12.0));
        match &self.sharing_notices.notices {
            Load::Loading => panel = panel.child(labels::LOADING),
            Load::Failed => {
                panel = panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(labels::UNAVAILABLE),
                        )
                        .child(
                            Button::new("workshop-sharing-notices-retry")
                                .outline()
                                .small()
                                .label(labels::RETRY)
                                .on_click(cx.listener(|page, _, _, _| {
                                    page.domains.store.invalidate_global(GlobalUnit::Sharing);
                                })),
                        ),
                );
            }
            Load::Ready(notices) => {
                for (index, notice) in notices.iter().enumerate() {
                    let receipt = match &self.sharing_notices.receipts {
                        Load::Ready(receipts) => receipts
                            .iter()
                            .find(|receipt| receipt.key == notice.notice.key),
                        _ => None,
                    };
                    panel = panel.child(self.sharing_notice_row(index, notice, receipt, cx));
                }
            }
        }
        match &self.sharing_notices.receipts {
            Load::Loading => panel = panel.child(labels::RECEIPTS_LOADING),
            Load::Failed => panel = panel.child(labels::RECEIPTS_UNAVAILABLE),
            Load::Ready(receipts) => {
                for (index, receipt) in receipts.iter().enumerate() {
                    let already_rendered = matches!(&self.sharing_notices.notices, Load::Ready(notices)
                        if notices.iter().any(|notice| notice.notice.key == receipt.key));
                    if !already_rendered {
                        panel = panel.child(self.local_receipt_row(index, receipt, cx));
                    }
                }
                if receipts.is_empty()
                    && matches!(&self.sharing_notices.notices, Load::Ready(notices) if notices.is_empty())
                    && matches!(&self.sharing_notices.stories, Load::Ready(stories) if stories.is_empty())
                {
                    panel = panel.child(labels::EMPTY);
                }
            }
        }
        match &self.sharing_notices.stories {
            Load::Loading => panel = panel.child(labels::LOADING),
            Load::Failed => panel = panel.child(labels::STORIES_UNAVAILABLE),
            Load::Ready(stories) => {
                for (index, notice) in stories.iter().enumerate() {
                    let project = hades::ticket::ProjectId(notice.project_id.clone());
                    let key = notice.story.key;
                    let execution_id = notice.story.execution_id;
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(labels::NEW_STORY)
                            .child(labels::story_project(&notice.project_id))
                            .child(
                                Button::new(("shared-story-open", index))
                                    .label(labels::OPEN_STORY)
                                    .on_click(
                                        cx.listener(move |_, _, _, cx| cx.emit(OpenReceivedStories(project.clone()))),
                                    ),
                            )
                            .child(
                                Button::new(("shared-story-dismiss", index))
                                    .label(labels::DISMISS)
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        let requests = page.domains.requests.clone();
                                        let task = page.domains.runtime.spawn(async move {
                                            dispatch_dismiss_received_story_notice(
                                                &requests,
                                                DismissReceivedStoryNoticeInput { key, execution_id },
                                            )
                                            .await
                                        });
                                        cx.spawn(async move |weak, app| {
                                            let result = task.await;
                                            let _ = weak.update(app, |page, cx| {
                                                if matches!(result, Ok(Ok(_))) {
                                                    page.domains.store.invalidate_global(GlobalUnit::Sharing);
                                                    page.refresh_sharing_notices(cx);
                                                } else {
                                                    page.sharing_notices.failure = Some(SharingActionFailure::Other);
                                                    cx.notify();
                                                }
                                            });
                                        })
                                        .detach();
                                    })),
                            ),
                    );
                }
            }
        }
        if let Some(failure) = self.sharing_notices.failure {
            panel = panel.child(match failure {
                SharingActionFailure::Stale => labels::STALE,
                SharingActionFailure::Conflict => labels::CONFLICT,
                SharingActionFailure::Other => labels::ACTION_FAILED,
            });
        }
        panel
    }

    fn sharing_notice_row(
        &self,
        index: usize,
        notice: &SharingNoticeRecord,
        receipt: Option<&SharingReceipt>,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = &notice.notice;
        let state = match body.state {
            SharingNoticeState::Invited => labels::INVITATION_PENDING,
            SharingNoticeState::Responded(SharingResponse::Accept) => labels::ACCEPTANCE_RECEIVED,
            SharingNoticeState::Responded(SharingResponse::Dismiss) => labels::DISMISSAL_RECEIVED,
            SharingNoticeState::Decided(SharingDecision::Approved) => labels::APPROVED,
            SharingNoticeState::Decided(SharingDecision::Denied) => labels::DENIED,
        };
        let key = body.key;
        let notice_revision = body.revision;
        let phase = receipt.map(|receipt| receipt.phase);
        let admitted = matches!(phase, Some(SharingReceiptPhase::Admitted));
        let revision_label = labels::revision(notice_revision);
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .border_t_1()
            .border_color(cx.theme().border)
            .pt(px(12.0))
            .child(labels::invitation(
                &project_view::key_hex(&key.invitation.0).to_uppercase(),
            ))
            .child(state)
            .child(revision_label)
            .child(
                notice
                    .signer
                    .as_ref()
                    .map_or(labels::SIGNER_UNAVAILABLE.to_owned(), |signer| {
                        labels::signed_by(&signer.to_string().to_uppercase())
                    }),
            )
            .child(match phase {
                Some(SharingReceiptPhase::Prepared) => labels::PREPARED,
                Some(SharingReceiptPhase::Admitted) => labels::ADMITTED,
                Some(SharingReceiptPhase::Committed) | None => labels::COMMITTED,
                Some(SharingReceiptPhase::Rejected) => labels::REJECTED,
            });
        if let Some(receipt) = receipt {
            row = row.child(match receipt.response {
                SharingReceiptResponseState::Pending => labels::RESPONSE_PENDING,
                SharingReceiptResponseState::Accepted => labels::ACCEPTANCE_RECEIVED,
                SharingReceiptResponseState::Dismissed => labels::DISMISSAL_RECEIVED,
            });
            if let Some(decision) = receipt.owner_decision {
                row = row.child(match decision {
                    SharingDecision::Approved => labels::APPROVED,
                    SharingDecision::Denied => labels::DENIED,
                });
            }
        }
        if admitted {
            row = row.child(labels::CONSENSUS_PENDING);
        }
        if matches!(body.state, SharingNoticeState::Invited) {
            let busy = self.sharing_notices.busy == Some(key);
            row = row.child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        Button::new(("myself-sharing-accept", index))
                            .label(labels::ACCEPT)
                            .disabled(busy)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.respond_to_sharing_notice(
                                    key,
                                    notice_revision,
                                    SharingInvitationResponse::Accept,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(("myself-sharing-dismiss", index))
                            .outline()
                            .label(labels::DISMISS)
                            .disabled(busy)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.respond_to_sharing_notice(
                                    key,
                                    notice_revision,
                                    SharingInvitationResponse::Dismiss,
                                    cx,
                                )
                            })),
                    ),
            );
        }
        row
    }

    fn local_receipt_row(
        &self,
        index: usize,
        receipt: &SharingReceipt,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let phase = match receipt.phase {
            SharingReceiptPhase::Prepared => labels::PREPARED,
            SharingReceiptPhase::Admitted => labels::ADMITTED,
            SharingReceiptPhase::Committed => labels::COMMITTED,
            SharingReceiptPhase::Rejected => labels::REJECTED,
        };
        let mut row = div()
            .id(("myself-sharing-receipt", index))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .border_t_1()
            .border_color(cx.theme().border)
            .pt(px(12.0))
            .child(labels::invitation(
                &project_view::key_hex(&receipt.key.invitation.0).to_uppercase(),
            ))
            .child(labels::revision(receipt.revision))
            .child(
                receipt
                    .signer
                    .as_ref()
                    .map_or(labels::SIGNER_UNAVAILABLE.to_owned(), |signer| {
                        labels::signed_by(&signer.to_string().to_uppercase())
                    }),
            )
            .child(phase)
            .child(match receipt.response {
                SharingReceiptResponseState::Pending => labels::RESPONSE_PENDING,
                SharingReceiptResponseState::Accepted => labels::ACCEPTANCE_RECEIVED,
                SharingReceiptResponseState::Dismissed => labels::DISMISSAL_RECEIVED,
            });
        if let Some(decision) = receipt.owner_decision {
            row = row.child(match decision {
                SharingDecision::Approved => labels::APPROVED,
                SharingDecision::Denied => labels::DENIED,
            });
        }
        if matches!(receipt.phase, SharingReceiptPhase::Admitted) {
            row = row.child(labels::CONSENSUS_PENDING);
        }
        row
    }
}

impl Render for SharingNotices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notices = self.render_sharing_notices(cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_3()
            .child(section_heading(labels::TITLE))
            .child(notices)
    }
}
