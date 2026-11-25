mod actor;
mod catalog;
mod domain;
mod handle;
mod messages;
mod runtime;
mod seam;
mod types;

pub use domain::TaskDomain;
#[cfg(feature = "qa")]
pub use messages::{AddStageTaskInput, SetTaskProgressInput, dispatch_add_stage_task, dispatch_set_task_progress};
pub use messages::{
    CheckTaskSetupEligibilityInput, ListStageTasksInput, ListTaskListsInput, ListTaskSchemasInput, SaveTaskListInput,
    SaveTaskSchemaInput, SetTaskSchemaAttachmentsInput, TaskBroadcast, task_operation_descriptors_with_root_error,
};
pub use messages::{
    dispatch_check_task_setup_eligibility, dispatch_list_stage_tasks, dispatch_list_task_lists,
    dispatch_list_task_schemas, dispatch_save_task_list, dispatch_save_task_schema,
    dispatch_set_task_schema_attachments,
};
pub use seam::{
    HeldStageTasks, attach_stage_tasks, detach_stage_tasks, reset_stage_tasks, restore_stage_tasks, take_stage_tasks,
};
pub use types::{
    StageTask, StageTaskSetup, StageTasks, TaskEntryDependency, TaskEntryId, TaskError, TaskField, TaskFieldKind,
    TaskId, TaskList, TaskListEntry, TaskListId, TaskProgress, TaskSchema, TaskSchemaId, TaskSetupIssue,
    TaskValidationCode,
};
