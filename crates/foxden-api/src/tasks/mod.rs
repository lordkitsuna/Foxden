//! Scheduled tasks and the manager that runs them.

pub mod activity_log_cleanup_task;
pub mod audio_normalization_task;
pub mod chapter_images_task;
pub mod file_cleanup_task;
pub mod library_scan_task;
pub mod lyric_scheduled_task;
pub mod media_segment_extraction_task;
pub mod scheduled_task;
pub mod scheduled_tasks_routes;
pub mod splashscreen_task;
pub mod task_manager;
pub mod task_trigger;
pub mod task_worker;
pub mod trickplay_images_task;
pub mod trickplay_move_task;
pub mod user_data_cleanup_task;
