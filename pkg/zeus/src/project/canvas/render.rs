use std::{
    cell::RefCell,
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};

use crate::settings::store::Workspace;
use gpui_kit::component::button::ButtonVariants as _;
use hades::project::canvas::{
    CanvasBlock, CanvasBuiltins, CanvasEngine, CanvasError, CanvasErrorKind, CanvasSession, evaluate_script,
};
use {crate::commands::CommandContext, crate::components::Button, crate::labels::canvas as labels};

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
    /// A Yach-built block tree rendered in place of any script; native tabs use the canvas blocks without Rhai.
    native: Option<Vec<CanvasBlock>>,
    builtins: CanvasBuiltins,
    workspace: Workspace,
    context: CommandContext,
    host: Rc<dyn CanvasHost>,
    read_only: bool,
    accordion_state: Rc<RefCell<HashMap<String, usize>>>,
    graph_selection: Rc<RefCell<HashMap<String, String>>>,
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
            native: None,
            builtins,
            workspace,
            context,
            host,
            read_only: false,
            accordion_state: Rc::new(RefCell::new(HashMap::new())),
            graph_selection: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    pub(crate) fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Disable live commands when the embedding ticket is no longer active.
    pub(crate) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Renders a Yach-built block tree; it never evaluates a script.
    pub(crate) fn native(
        blocks: Vec<CanvasBlock>,
        builtins: CanvasBuiltins,
        workspace: Workspace,
        context: CommandContext,
        host: Rc<dyn CanvasHost>,
    ) -> Self {
        let mut view = Self::new(None, builtins, workspace, context, host);
        view.native = Some(blocks);
        view
    }

    /// Shows a Yach-built block tree in place of any script, keeping selection state.
    pub(crate) fn set_native(
        &mut self,
        blocks: Vec<CanvasBlock>,
        builtins: CanvasBuiltins,
        workspace: Workspace,
        context: CommandContext,
        cx: &mut Context<Self>,
    ) {
        self.native = Some(blocks);
        self.builtins = builtins;
        self.workspace = workspace;
        self.context = context;
        cx.notify();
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
        if self.script != script || self.native.is_some() {
            self.accordion_state.borrow_mut().clear();
            self.graph_selection.borrow_mut().clear();
        }
        self.native = None;
        self.script = script;
        self.builtins = builtins;
        self.workspace = workspace;
        self.context = context;
        cx.notify();
    }
}

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(blocks) = self.native.clone() {
            return self.render_tree(blocks, window, cx);
        }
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
                reason: hades::project::CanvasErrorReason::Panic,
                kind: CanvasErrorKind::Panic,
            })
        });
        match result {
            Ok(tree) => self.render_tree(tree, window, cx),
            Err(error) => div().child(errors::render_error(&error, cx)),
        }
    }
}

impl CanvasView {
    fn render_tree(&self, tree: Vec<CanvasBlock>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut root = div().flex().flex_col().gap_3();
        let state = blocks::RenderState {
            workspace: &self.workspace,
            context: &self.context,
            host: self.host.as_ref(),
            read_only: self.read_only,
            accordion_state: &self.accordion_state,
            graph_selection: &self.graph_selection,
        };
        for (index, block) in tree.into_iter().enumerate() {
            root = root.child(blocks::render_block(block, index.to_string(), &state, window, cx));
        }
        root
    }
}
