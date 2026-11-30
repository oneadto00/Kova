pub mod check;
pub mod graph;
pub mod job;
pub mod service;

use std::sync::Arc;

use crate::dag::check::CheckRunner;
use crate::dag::job::JobRunner;
use crate::dag::service::ServiceManager;
use crate::hub::artifact::ArtifactRegistry;
use crate::security::SecurityEngine;
use crate::storage::KernelStorage;
use crate::telemetry::TelemetryEngine;

/// P1 · Execution & DAG Engine composite primitive (`Service`, `Job/Pipeline`, `Check/TestRun`).
pub struct DagEngine {
    pub services: Arc<ServiceManager>,
    pub jobs: Arc<JobRunner>,
    pub checks: Arc<CheckRunner>,
}

impl DagEngine {
    pub fn new(
        storage: Arc<KernelStorage>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
        artifacts: Arc<ArtifactRegistry>,
    ) -> Self {
        let services = Arc::new(ServiceManager::new(
            Arc::clone(&storage),
            Arc::clone(&security),
            Arc::clone(&telemetry),
        ));
        let jobs = Arc::new(JobRunner::new(
            storage,
            Arc::clone(&security),
            Arc::clone(&telemetry),
            artifacts,
        ));
        let checks = Arc::new(CheckRunner::new(security, telemetry));
        Self {
            services,
            jobs,
            checks,
        }
    }

    pub async fn shutdown(&self) {
        self.services.shutdown_all().await;
    }
}
