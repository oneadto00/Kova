pub mod audit;
pub mod gate;
pub mod network;
pub mod vault;

use std::path::Path;
use std::sync::Arc;

use kova_protocol::rpc::RpcError;

use crate::security::audit::AuditLogger;
use crate::security::gate::SafetyGate;
use crate::security::network::NetworkAndToolchainManager;
use crate::security::vault::{Redactor, SecretVault};
use crate::storage::KernelStorage;

/// P5 · Secret, Network & Safety Gate composite primitive.
pub struct SecurityEngine {
    pub redactor: Redactor,
    pub vault: Arc<SecretVault>,
    pub gate: Arc<SafetyGate>,
    pub audit: Arc<AuditLogger>,
    pub network: Arc<NetworkAndToolchainManager>,
}

impl SecurityEngine {
    pub fn new(kova_home: &Path, storage: Arc<KernelStorage>) -> Result<Self, RpcError> {
        let redactor = Redactor::new();
        let vault = Arc::new(SecretVault::open(kova_home, redactor.clone())?);
        let gate = Arc::new(SafetyGate::new(Arc::clone(&storage), redactor.clone()));
        let audit = Arc::new(AuditLogger::new(Arc::clone(&storage), redactor.clone()));
        let network = Arc::new(NetworkAndToolchainManager::new(
            kova_home.to_path_buf(),
            storage,
        ));
        Ok(Self {
            redactor,
            vault,
            gate,
            audit,
            network,
        })
    }
}
