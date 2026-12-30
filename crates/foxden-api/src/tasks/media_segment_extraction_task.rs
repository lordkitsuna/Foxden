//! `MediaSegmentExtractionTask`: Jellyfin's "Media Segment Scan"
//! (`Emby.Server.Implementations/ScheduledTasks/Tasks/MediaSegmentExtractionTask.cs`),
//! which runs the segment plugins every 12 hours. Here it runs the audio
//! comparison (`segment_detection`, ADR 0031), also after each full
//! library scan; chapter segments need no task.

use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::dto::task_trigger_dto;
use crate::library::segment_detection;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskRun;

/// The Media Segment Scan task.
#[derive(Debug, Default)]
pub struct MediaSegmentExtractionTask;

impl ScheduledTask for MediaSegmentExtractionTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.MediaSegmentExtractionTask"
    }

    fn is_configurable(&self) -> bool {
        false
    }

    fn key(&self) -> &'static str {
        "TaskExtractMediaSegments"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskExtractMediaSegments"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskExtractMediaSegmentsDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn runs_after_library_scans(&self) -> bool {
        true
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(task_trigger_dto::time_of_day_ticks(12)),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            (context.progress)(0.0);
            segment_detection::detect_all(context.state, context.progress, context.cancel).await?;
            (context.progress)(100.0);
            Ok(())
        })
    }
}
