mod assignments;
mod builtin;
mod editor;
mod import;
mod intake;
mod library;
mod markdown;
mod responses;

use aves::bus::BusRpcContext;
use gpui::{Context, Div};
use serde_json::{Error as JsonError, Value};
use tokio::task::JoinError;

use crate::workshop::WorkshopPage;
use hades::app::discuss_context_operation;
use hades::utils::error::YachError;

use assignments::TeamAssignments;
pub(in crate::workshop) use library::TeamState;

#[derive(Debug, thiserror::Error)]
enum TeamError {
    #[error("unknown Discuss operation: {0}")]
    UnknownOperation(&'static str),
    #[error(transparent)]
    Bus(#[from] YachError),
    #[error(transparent)]
    Decode(#[from] JsonError),
    #[error(transparent)]
    Task(#[from] JoinError),
}

async fn dispatch(context: BusRpcContext, name: &'static str, input: Value) -> Result<Value, TeamError> {
    let operation = discuss_context_operation(name).ok_or(TeamError::UnknownOperation(name))?;
    Ok((operation.dispatch)(context, input).await?)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TeamSegment {
    #[default]
    Teams,
    Agents,
    Skills,
    Responses,
}

pub(super) fn render(segment: TeamSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    library::render(segment, page, cx)
}
