pub mod artifact;
pub mod connection;
pub mod preview_bridge;
pub mod workspace;

use std::sync::Arc;

use kova_protocol::rpc::RpcError;

use crate::hub::artifact::ArtifactRegistry;
use crate::hub::connection::ConnectionRegistry;
use crate::hub::preview_bridge::PreviewBridge;
use crate::hub::workspace::WorkspaceHub;
use crate::security::vault::Redactor;
use crate::storage::KernelStorage;
use crate::telemetry::event_bus::EventBus;

/// P3 · Workspace, Connection & Artifact Hub composite primitive.
pub struct HubEngine {
    pub workspaces: Arc<WorkspaceHub>,
    pub connections: Arc<ConnectionRegistry>,
    pub artifacts: Arc<ArtifactRegistry>,
    pub preview_bridge: Arc<PreviewBridge>,
}

impl HubEngine {
    pub async fn new(
        storage: Arc<KernelStorage>,
        redactor: Redactor,
        event_bus: Arc<EventBus>,
    ) -> Result<Self, RpcError> {
        let workspaces = Arc::new(WorkspaceHub::new(Arc::clone(&storage), event_bus));
        let connections = Arc::new(ConnectionRegistry::new(Arc::clone(&storage), redactor));
        let artifacts = Arc::new(ArtifactRegistry::new(storage));
        let preview_bridge =
            Arc::new(PreviewBridge::start(Arc::clone(&workspaces), Arc::clone(&artifacts)).await?);
        Ok(Self {
            workspaces,
            connections,
            artifacts,
            preview_bridge,
        })
    }

    pub fn shutdown(&self) {
        self.workspaces.shutdown_watchers();
        self.preview_bridge.shutdown();
    }
}
