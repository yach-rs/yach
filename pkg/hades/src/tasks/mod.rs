mod actor;
mod capture_ingress;
mod catalog;
mod domain;
mod file_declarations;
mod handle;
mod messages;
mod runtime;
mod seam;
mod types;

pub(crate) use file_declarations::declared_file_paths;

pub use domain::{TaskDomain, TaskSudoService};
#[cfg(feature = "qa")]
pub use messages::{AddStageTaskInput, SetTaskProgressInput, dispatch_add_stage_task, dispatch_set_task_progress};
pub use messages::{
    CheckTaskSetupEligibilityInput, ListStageTasksInput, ListTaskListsInput, ListTaskSchemasInput, SaveTaskListInput,
    SaveTaskSchemaInput, SetTaskSchemaAttachmentsInput, TaskBroadcast, task_operation_descriptors_with_root_error,
};
pub use messages::{
    CountWorkbookReferencesInput, DeleteTaskListInput, DeleteTaskSchemaInput, GetStageTaskInput, SetTaskPayloadInput,
    dispatch_count_workbook_references, dispatch_delete_task_list, dispatch_delete_task_schema,
    dispatch_get_stage_task, dispatch_set_task_payload,
};
pub use messages::{
    ListTaskSchemaCaptureFieldsInput, ReadTicketFileDeclarationsInput, SetTaskSchemaCaptureFieldInput,
    TaskSchemaCaptureFieldSetOutput, TaskSchemaCaptureFieldsListedOutput, TicketFileDeclarationsReadOutput,
};
pub use messages::{StageTaskReadOutput, StageTasksListedOutput};
pub use messages::{
    dispatch_check_task_setup_eligibility, dispatch_list_stage_tasks, dispatch_list_task_lists,
    dispatch_list_task_schemas, dispatch_save_task_list, dispatch_save_task_schema,
    dispatch_set_task_schema_attachments,
};
pub use seam::{
    HeldStageTasks, attach_stage_tasks, detach_stage_tasks, reset_stage_tasks, restore_stage_tasks, take_stage_tasks,
};
pub(crate) use seam::{
    insert_review_task, pin_review_task_schema, purge_ticket_tasks, read_ticket_stage_plans, validate_review_task,
};
pub use types::{
    StageTask, StageTaskDetail, StageTaskSetup, StageTasks, TaskEntryDependency, TaskEntryId, TaskError, TaskField,
    TaskFieldKind, TaskFileDeclaration, TaskId, TaskKind, TaskList, TaskListEntry, TaskListId, TaskProgress,
    TaskSchema, TaskSchemaCaptureField, TaskSchemaId, TaskSetupIssue, TaskValidationCode,
};
