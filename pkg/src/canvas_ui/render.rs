use std::{
    cell::RefCell,
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use gpui::{AnyElement, App, Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Window, div};

use crate::application_runtime::Workspace;
use crate::application_ui::{CommandContext, components::Button, labels::canvas as labels};
use crate::project::canvas::{
    CanvasBuiltins, CanvasEngine, CanvasError, CanvasErrorKind, CanvasSession, evaluate_script,
};
use gpui_kit::component::button::ButtonVariants as _;

use super::{blocks, errors};

/// The host supplies a retained session view; canvas never accesses feature internals.
pub(crate) trait CanvasHost {
    fn live_session(&self, session: &CanvasSession, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
}

/// The host must forward this event with its context to the shell's registered
/// command dispatch path, exactly like a frame action; it must not call domain
/// services or execute a command directly. The ticket host owns that wiring.
pub(crate) enum CanvasEvent {
    ExecuteCommand(&'static str, CommandContext),
    AskSonya,
}

/// All data and capabilities are supplied by the embedding surface.
pub(crate) struct CanvasView {
    script: Option<(String, String)>,
    builtins: CanvasBuiltins,
    workspace: Workspace,
    context: CommandContext,
    host: Rc<dyn CanvasHost>,
    read_only: bool,
    accordion_state: Rc<RefCell<HashMap<String, usize>>>,
}

impl EventEmitter<CanvasEvent> for CanvasView {}

impl CanvasView {
    pub(crate) fn new(
        script: Option<(String, String)>,
        builtins: CanvasBuiltins,
        workspace: Workspace,
        context: CommandContext,
        host: Rc<dyn CanvasHost>,
    ) -> Self {
        Self {
            script,
            builtins,
            workspace,
            context,
            host,
            read_only: false,
            accordion_state: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    pub(crate) fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Replace the resolved script and facts when the host receives an update.
    pub(crate) fn update(
        &mut self,
        script: Option<(String, String)>,
        builtins: CanvasBuiltins,
        workspace: Workspace,
        context: CommandContext,
        cx: &mut Context<Self>,
    ) {
        if self.script != script {
            self.accordion_state.borrow_mut().clear();
        }
        self.script = script;
        self.builtins = builtins;
        self.workspace = workspace;
        self.context = context;
        cx.notify();
    }
}

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((id, source)) = &self.script else {
            return div()
                .flex()
                .items_center()
                .gap_2()
                .child(labels::NO_LAYOUT)
                .children((!self.read_only).then(|| {
                    Button::new("canvas-ask-sonya")
                        .label(labels::ASK_SONYA)
                        .ghost()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(CanvasEvent::AskSonya)))
                }));
        };
        // Catch the entire compilation, evaluation and tree validation boundary.
        let result = catch_unwind(AssertUnwindSafe(|| {
            evaluate_script(&CanvasEngine::new(), id, source, &self.builtins)
        }))
        .unwrap_or_else(|_| {
            Err(CanvasError {
                script: id.clone(),
                line: None,
                column: None,
                reason: crate::project::CanvasErrorReason::Panic,
                kind: CanvasErrorKind::Panic,
            })
        });
        match result {
            Ok(tree) => {
                let mut root = div().flex().flex_col().gap_3();
                let state = blocks::RenderState {
                    workspace: &self.workspace,
                    context: &self.context,
                    host: self.host.as_ref(),
                    read_only: self.read_only,
                    accordion_state: &self.accordion_state,
                };
                for (index, block) in tree.into_iter().enumerate() {
                    root = root.child(blocks::render_block(block, index.to_string(), &state, window, cx));
                }
                root
            }
            Err(error) => div().child(errors::render_error(&error, cx)),
        }
    }
}
