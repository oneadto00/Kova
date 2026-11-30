pub mod osc;
pub mod pty;
pub mod query;
pub mod vt;
pub mod zsh_init;

use std::path::PathBuf;
use std::sync::Arc;

use crate::hub::artifact::ArtifactRegistry;
use crate::hub::connection::ConnectionRegistry;
use crate::security::SecurityEngine;
use crate::session::pty::PtyManager;
use crate::session::query::QuerySessionManager;
use crate::telemetry::TelemetryEngine;

/// P2 · Interactive Session Engine composite primitive (PTY + VT + Query Session).
pub struct SessionEngine {
    pub pty: Arc<PtyManager>,
    pub query: Arc<QuerySessionManager>,
}

impl SessionEngine {
    pub fn new(
        kova_home: PathBuf,
        connections: Arc<ConnectionRegistry>,
        artifacts: Arc<ArtifactRegistry>,
        security: Arc<SecurityEngine>,
        telemetry: Arc<TelemetryEngine>,
    ) -> Self {
        let pty = Arc::new(PtyManager::new(
            kova_home.clone(),
            security.redactor.clone(),
            Arc::clone(&telemetry),
        ));
        let query = Arc::new(QuerySessionManager::new(
            kova_home,
            connections,
            artifacts,
            security,
            telemetry,
        ));
        Self { pty, query }
    }

    pub fn shutdown(&self) {
        self.pty.shutdown_all();
    }
}
