use std::{
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
};

use rhai::{AST, ASTNode, Dynamic, Engine, EvalAltResult, Expr, Map, Scope};

use super::blocks::{CanvasBlock, CanvasError, CanvasErrorKind, CanvasErrorReason, validate_block_tree};
use super::builtins::CanvasBuiltins;

const MAX_SCRIPT_BYTES: usize = 65_536;

/// A fresh, restricted Rhai engine with no host I/O functions registered.
pub struct CanvasEngine {
    engine: Engine,
    registered_functions: HashSet<String>,
}

impl Default for CanvasEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CanvasEngine {
    pub fn new() -> Self {
        let mut engine = Engine::new();
        engine.set_max_operations(10_000);
        engine.set_max_call_levels(32);
        engine.set_max_expr_depths(64, 32);
        engine.set_max_array_size(1_024);
        engine.set_max_map_size(1_024);
        engine.set_max_string_size(65_536);
        engine.set_max_variables(256);
        engine.set_max_functions(128);
        // Canvas scripts cannot import modules or write to the host console.
        engine.set_max_modules(0);
        engine.on_print(|_| {});
        engine.on_debug(|_, _, _| {});
        engine.register_fn("section_heading", |text: String| {
            node("section_heading", [("text", text.into())])
        });
        engine.register_fn("text", |text: String| node("text", [("text", text.into())]));
        engine.register_fn("markdown", |text: String| node("markdown", [("text", text.into())]));
        engine.register_fn("graph", |direction: String, nodes: rhai::Array, edges: rhai::Array| {
            node(
                "graph",
                [
                    ("direction", direction.into()),
                    ("nodes", nodes.into()),
                    ("edges", edges.into()),
                ],
            )
        });
        engine.register_fn("drawing", |width: Dynamic, height: Dynamic, elements: rhai::Array| {
            node(
                "drawing",
                [("width", width), ("height", height), ("elements", elements.into())],
            )
        });
        engine.register_fn("label_value", |label: String, value: String| {
            node("label_value", [("label", label.into()), ("value", value.into())])
        });
        engine.register_fn("status_line", |status: String, reason: String| {
            node("status_line", [("status", status.into()), ("reason", reason.into())])
        });
        engine.register_fn("code", |text: String| node("code", [("text", text.into())]));
        engine.register_fn("avatar", |name: String, identity: String| {
            node("avatar", [("name", name.into()), ("identity", identity.into())])
        });
        engine.register_fn(
            "command_button",
            |label: String, command: String, scope: String, scope_id: String| {
                node(
                    "command_button",
                    [
                        ("label", label.into()),
                        ("command", command.into()),
                        ("scope", scope.into()),
                        ("scope_id", scope_id.into()),
                    ],
                )
            },
        );
        engine.register_fn("row", |children: rhai::Array| {
            node("row", [("children", children.into())])
        });
        engine.register_fn("column", |children: rhai::Array| {
            node("column", [("children", children.into())])
        });
        engine.register_fn("accordion_section", |title: String, children: rhai::Array| {
            node(
                "accordion_section",
                [("title", title.into()), ("children", children.into())],
            )
        });
        engine.register_fn("accordion", |sections: rhai::Array| {
            node("accordion", [("sections", sections.into())])
        });
        engine.register_fn("canvas", |children: rhai::Array| {
            node("canvas", [("children", children.into())])
        });
        engine.register_fn("live_session", || node("live_session", []));
        engine.register_fn("ticked_list", |items: rhai::Array| {
            node("ticked_list", [("items", items.into())])
        });
        engine.register_fn("table", |columns: rhai::Array, rows: rhai::Array| {
            node("table", [("columns", columns.into()), ("rows", rows.into())])
        });
        engine.register_fn(
            "proportional_bar",
            |passed: i64, failed: i64, running: i64, waiting: i64| {
                node(
                    "proportional_bar",
                    [
                        ("passed", passed.into()),
                        ("failed", failed.into()),
                        ("running", running.into()),
                        ("waiting", waiting.into()),
                    ],
                )
            },
        );
        engine.register_fn("commit_list", |commits: rhai::Array| {
            node("commit_list", [("commits", commits.into())])
        });
        engine.register_fn("commit_graph", |commits: rhai::Array| {
            node("commit_graph", [("commits", commits.into())])
        });
        let registered_functions = engine
            .collect_fn_metadata(None, |info| Some(info.metadata.name.to_string()), true)
            .into_iter()
            .collect();
        Self {
            engine,
            registered_functions,
        }
    }
}

/// Evaluates once on the caller's thread and validates the returned typed block tree.
pub fn evaluate_script(
    engine: &CanvasEngine,
    script_id: &str,
    source: &str,
    builtins: &CanvasBuiltins,
) -> Result<Vec<CanvasBlock>, CanvasError> {
    if source.len() > MAX_SCRIPT_BYTES {
        return Err(CanvasError {
            script: script_id.to_owned(),
            line: None,
            column: None,
            reason: CanvasErrorReason::ScriptTooLarge,
            kind: CanvasErrorKind::Limit,
        });
    }
    let ast = engine.engine.compile(source).map_err(|error| {
        let position = error.position();
        CanvasError {
            script: script_id.to_owned(),
            line: position.line(),
            column: position.position(),
            reason: CanvasErrorReason::Interpreter(error.to_string()),
            kind: CanvasErrorKind::Parse,
        }
    })?;
    validate_function_calls(engine, &ast, script_id)?;
    let mut scope = Scope::new();
    if !builtins.project_only {
        scope.push_dynamic("ticket", builtins.to_rhai());
    }
    if let Some(project) = &builtins.project {
        let value = project.to_rhai().map_err(|error| CanvasError {
            script: script_id.to_owned(),
            line: None,
            column: None,
            reason: CanvasErrorReason::Interpreter(error.to_string()),
            kind: CanvasErrorKind::Evaluation,
        })?;
        scope.push_dynamic("project", value);
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        engine
            .engine
            .eval_ast_with_scope::<Dynamic>(&mut scope, &ast)
    }));
    let value = match result {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => {
            let position = error.position();
            let kind = if is_limit_error(error.as_ref()) {
                CanvasErrorKind::Limit
            } else {
                CanvasErrorKind::Evaluation
            };
            return Err(CanvasError {
                script: script_id.to_owned(),
                line: position.line(),
                column: position.position(),
                reason: CanvasErrorReason::Interpreter(error.to_string()),
                kind,
            });
        }
        Err(_) => {
            return Err(CanvasError {
                script: script_id.to_owned(),
                line: None,
                column: None,
                reason: CanvasErrorReason::Panic,
                kind: CanvasErrorKind::Panic,
            });
        }
    };
    validate_block_tree(value, builtins, script_id)
}

fn validate_function_calls(engine: &CanvasEngine, ast: &AST, script_id: &str) -> Result<(), CanvasError> {
    let script_functions: HashSet<&str> = ast.iter_functions().map(|function| function.name).collect();
    let mut refusal = None;
    ast.walk(&mut |path| {
        let Some(ASTNode::Expr(expression)) = path.last() else {
            return true;
        };
        let (call, position) = match expression {
            Expr::FnCall(call, position) | Expr::MethodCall(call, position) => (call, position),
            _ => return true,
        };
        if call.op_token.is_some() {
            return true;
        }
        if call.is_qualified()
            || (!engine.registered_functions.contains(call.name.as_str())
                && !script_functions.contains(call.name.as_str()))
        {
            refusal = Some(CanvasError {
                script: script_id.to_owned(),
                line: position.line(),
                column: position.position(),
                reason: CanvasErrorReason::UnknownFunction(call.name.to_string()),
                kind: CanvasErrorKind::UnknownFunction,
            });
            return false;
        }
        true
    });
    refusal.map_or(Ok(()), Err)
}

fn is_limit_error(error: &EvalAltResult) -> bool {
    matches!(
        error,
        EvalAltResult::ErrorTooManyOperations(_)
            | EvalAltResult::ErrorTooManyVariables(_)
            | EvalAltResult::ErrorTooManyModules(_)
            | EvalAltResult::ErrorStackOverflow(_)
            | EvalAltResult::ErrorDataTooLarge(_, _)
    )
}

fn node<const N: usize>(kind: &str, fields: [(&str, Dynamic); N]) -> Map {
    let mut map = Map::new();
    map.insert("type".into(), kind.into());
    map.extend(fields.into_iter().map(|(key, value)| (key.into(), value)));
    map
}
