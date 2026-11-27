use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
};

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, IntoElement, ParentElement as _, Render, RenderImage, SharedString,
    Styled as _, Window, div,
};

use gpui_kit::component::button::ButtonVariants as _;
use hades::project::canvas::{
    CanvasBlock, CanvasBuiltins, CanvasEngine, CanvasError, CanvasErrorKind, CanvasSession, evaluate_script,
};
use resvg::usvg::fontdb::Database;

use crate::application::theme::bundled_font_data;
use crate::settings::store::Workspace;
use {crate::commands::CommandContext, crate::components::Button, crate::labels::canvas as labels};

use super::{blocks, errors};

const MERMAID_MAX_ENTRIES: usize = 32;
const MERMAID_MAX_BYTES: usize = 32 * 1024 * 1024;

pub(super) type SharedMermaidCache = Arc<Mutex<MermaidCache>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct MermaidKey(pub(super) u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct WorkId(u64);

pub(super) enum MermaidLookup {
    Ready(Arc<RenderImage>),
    Failed(SharedString),
    Pending { start: Option<WorkId> },
}

enum MermaidValue {
    Queued(WorkId),
    Ready(Arc<RenderImage>, usize),
    Failed(SharedString),
}

struct MermaidEntry {
    value: MermaidValue,
    last_use: u64,
}

pub(super) struct MermaidCache {
    fonts: Arc<Database>,
    entries: HashMap<MermaidKey, MermaidEntry>,
    next_work: u64,
    in_flight: Option<WorkId>,
    use_sequence: u64,
    current: HashSet<MermaidKey>,
}

impl MermaidCache {
    pub(super) fn new() -> Self {
        let mut fonts = Database::new();
        for bytes in bundled_font_data() {
            fonts.load_font_data(bytes.to_vec());
        }
        Self {
            fonts: Arc::new(fonts),
            entries: HashMap::new(),
            next_work: 0,
            in_flight: None,
            use_sequence: 0,
            current: HashSet::new(),
        }
    }

    pub(super) fn fonts(&self) -> Arc<Database> {
        Arc::clone(&self.fonts)
    }

    pub(super) fn lookup(&mut self, key: MermaidKey, path: &str) -> MermaidLookup {
        self.current.insert(key);
        self.use_sequence = self
            .use_sequence
            .checked_add(1)
            .expect("Mermaid use sequence exhausted");
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_use = self.use_sequence;
            return match &entry.value {
                MermaidValue::Queued(_) => MermaidLookup::Pending { start: None },
                MermaidValue::Ready(image, _) => MermaidLookup::Ready(Arc::clone(image)),
                MermaidValue::Failed(reason) => MermaidLookup::Failed(reason.clone()),
            };
        }
        if self.in_flight.is_some() {
            return MermaidLookup::Pending { start: None };
        }
        while self.entries.len() >= MERMAID_MAX_ENTRIES {
            if !self.evict_oldest() {
                return MermaidLookup::Failed(labels::mermaid_raster_budget_exceeded(path).into());
            }
        }
        self.next_work = self
            .next_work
            .checked_add(1)
            .expect("Mermaid work identity exhausted");
        let work = WorkId(self.next_work);
        self.in_flight = Some(work);
        self.entries.insert(
            key,
            MermaidEntry {
                value: MermaidValue::Queued(work),
                last_use: self.use_sequence,
            },
        );
        MermaidLookup::Pending { start: Some(work) }
    }

    pub(super) fn publish(
        &mut self,
        key: MermaidKey,
        work: WorkId,
        result: Result<Arc<RenderImage>, SharedString>,
        path: &str,
    ) -> bool {
        if self.in_flight == Some(work) {
            self.in_flight = None;
        }
        if !self
            .entries
            .get(&key)
            .is_some_and(|entry| matches!(entry.value, MermaidValue::Queued(id) if id == work))
        {
            return false;
        }
        let value = match result {
            Ok(image) => {
                let size = image.size(0);
                let bytes = usize::from(size.width)
                    .saturating_mul(usize::from(size.height))
                    .saturating_mul(4);
                while self.raster_bytes().saturating_add(bytes) > MERMAID_MAX_BYTES
                    || self.entries.len() > MERMAID_MAX_ENTRIES
                {
                    if !self.evict_oldest() {
                        break;
                    }
                }
                if self.raster_bytes().saturating_add(bytes) > MERMAID_MAX_BYTES
                    || self.entries.len() > MERMAID_MAX_ENTRIES
                {
                    MermaidValue::Failed(labels::mermaid_raster_budget_exceeded(path).into())
                } else {
                    MermaidValue::Ready(image, bytes)
                }
            }
            Err(reason) => MermaidValue::Failed(reason),
        };
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.value = value;
            true
        } else {
            false
        }
    }

    fn raster_bytes(&self) -> usize {
        self.entries
            .values()
            .map(|entry| match &entry.value {
                MermaidValue::Ready(_, bytes) => *bytes,
                _ => 0,
            })
            .sum()
    }

    fn evict_oldest(&mut self) -> bool {
        let key = self
            .entries
            .iter()
            .filter(|(key, entry)| !self.current.contains(key) && !matches!(entry.value, MermaidValue::Queued(_)))
            .min_by_key(|(_, entry)| entry.last_use)
            .map(|(key, _)| *key);
        key.is_some_and(|key| self.entries.remove(&key).is_some())
    }

    pub(super) fn begin_evaluation(&mut self) {
        self.current.clear();
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.current.clear();
        self.next_work = self
            .next_work
            .checked_add(1)
            .expect("Mermaid work identity exhausted");
    }
}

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
    pub(super) mermaid: SharedMermaidCache,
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
            mermaid: Arc::new(Mutex::new(MermaidCache::new())),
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
            self.mermaid
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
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
        self.mermaid
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .begin_evaluation();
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
            mermaid: &self.mermaid,
        };
        for (index, block) in tree.into_iter().enumerate() {
            root = root.child(blocks::render_block(block, index.to_string(), &state, window, cx));
        }
        root
    }
}

#[cfg(test)]
mod mermaid_cache_tests {
    use std::sync::Arc;

    use gpui::RenderImage;
    use image::{Frame, RgbaImage};

    use super::{MermaidCache, MermaidKey, MermaidLookup, WorkId};

    fn image(width: u32, height: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(width, height))]))
    }

    fn book(cache: &mut MermaidCache, key: u64) -> WorkId {
        match cache.lookup(MermaidKey(key), "block") {
            MermaidLookup::Pending { start: Some(work) } => work,
            _ => panic!("expected a new booking"),
        }
    }

    fn add(cache: &mut MermaidCache, key: u64, image: Arc<RenderImage>) {
        let work = book(cache, key);
        assert!(cache.publish(MermaidKey(key), work, Ok(image), "block"));
    }

    #[test]
    fn books_only_one_work_item() {
        let mut cache = MermaidCache::new();
        let work = book(&mut cache, 1);
        assert!(matches!(
            cache.lookup(MermaidKey(1), "block"),
            MermaidLookup::Pending { start: None }
        ));
        assert!(matches!(
            cache.lookup(MermaidKey(2), "block"),
            MermaidLookup::Pending { start: None }
        ));
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.publish(MermaidKey(1), work, Ok(image(1, 1)), "block"));
        assert!(matches!(
            cache.lookup(MermaidKey(2), "block"),
            MermaidLookup::Pending { start: Some(_) }
        ));
    }

    #[test]
    fn publication_checks_identity_and_clear_invalidates_work() {
        let mut cache = MermaidCache::new();
        let first = book(&mut cache, 1);
        assert!(!cache.publish(MermaidKey(1), WorkId(first.0 + 1), Ok(image(1, 1)), "block"));
        cache.clear();
        assert!(matches!(
            cache.lookup(MermaidKey(1), "block"),
            MermaidLookup::Pending { start: None }
        ));
        assert!(!cache.publish(MermaidKey(1), first, Ok(image(1, 1)), "block"));
        let second = book(&mut cache, 1);
        assert_ne!(first, second);
        let expected = image(1, 1);
        assert!(cache.publish(MermaidKey(1), second, Ok(expected.clone()), "block"));
        match cache.lookup(MermaidKey(1), "block") {
            MermaidLookup::Ready(actual) => assert!(Arc::ptr_eq(&actual, &expected)),
            _ => panic!("expected ready image"),
        }
    }

    #[test]
    fn evicts_oldest_non_current_entries_first() {
        let mut cache = MermaidCache::new();
        let large = image(2048, 1024);
        for key in 0..4 {
            add(&mut cache, key, large.clone());
        }
        cache.begin_evaluation();
        assert!(matches!(cache.lookup(MermaidKey(0), "block"), MermaidLookup::Ready(_)));
        add(&mut cache, 4, large.clone());
        assert!(cache.entries.contains_key(&MermaidKey(0)));
        assert!(!cache.entries.contains_key(&MermaidKey(1)));
        add(&mut cache, 5, large);
        assert!(!cache.entries.contains_key(&MermaidKey(2)));
        assert!(cache.entries.contains_key(&MermaidKey(3)));
    }

    #[test]
    fn budget_failure_preserves_current_images() {
        let mut cache = MermaidCache::new();
        let large = image(2048, 1024);
        for key in 0..4 {
            add(&mut cache, key, large.clone());
        }
        add(&mut cache, 4, image(1, 1));
        match cache.lookup(MermaidKey(4), "fifth") {
            MermaidLookup::Failed(reason) => assert_eq!(
                reason.as_ref(),
                crate::labels::canvas::mermaid_raster_budget_exceeded("block")
            ),
            _ => panic!("expected budget failure"),
        }
        for key in 0..4 {
            assert!(matches!(
                cache.lookup(MermaidKey(key), "block"),
                MermaidLookup::Ready(_)
            ));
        }
    }

    #[test]
    fn entry_limit_does_not_evict_current_entries() {
        let mut cache = MermaidCache::new();
        let small = image(1, 1);
        for key in 0..32 {
            add(&mut cache, key, small.clone());
        }
        assert!(matches!(
            cache.lookup(MermaidKey(32), "block"),
            MermaidLookup::Failed(_)
        ));
        assert_eq!(cache.entries.len(), 32);
        cache.begin_evaluation();
        add(&mut cache, 32, small);
        assert_eq!(cache.entries.len(), 32);
        assert!(!cache.entries.contains_key(&MermaidKey(0)));
    }
}
