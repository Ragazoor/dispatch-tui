//! [`Services`] — the services, built once per process.
//!
//! The board's composition root (`TuiRuntime::bootstrap`) builds one set and
//! hands it to both the TUI runtime and the MCP server, so a keypress and an
//! agent's tool call go through the same `TaskService` rather than two built
//! from the same handles.

use std::sync::Arc;

use super::{
    EpicService, EpicServiceApi, LearningService, LearningServiceApi, PeopleService, TaskService,
    TaskServiceApi, WorkPackageService, WorkPackageServiceApi,
};
use crate::embeddings::EmbeddingService;
use crate::process::ProcessRunner;
use crate::store;

/// Cheap to clone: each field is a shared handle.
#[derive(Clone)]
pub struct Services {
    pub tasks: Arc<dyn TaskServiceApi>,
    pub epics: Arc<dyn EpicServiceApi>,
    pub learnings: Arc<dyn LearningServiceApi>,
    pub work_packages: Arc<dyn WorkPackageServiceApi>,
    pub people: Arc<PeopleService>,
}

impl Services {
    pub fn new(
        db: Arc<dyn store::TaskStore>,
        runner: Arc<dyn ProcessRunner>,
        embedding_service: Arc<EmbeddingService>,
        home: Option<String>,
        bots_conf: std::path::PathBuf,
    ) -> Self {
        Self {
            tasks: Arc::new(TaskService::new(db.clone(), runner, home).with_bots_conf(bots_conf)),
            epics: Arc::new(EpicService::new(db.clone())),
            work_packages: Arc::new(WorkPackageService::new(db.clone())),
            people: Arc::new(PeopleService::new(db.clone())),
            learnings: Arc::new(LearningService::new(db, embedding_service)),
        }
    }
}
