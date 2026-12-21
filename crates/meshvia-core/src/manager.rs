use crate::config::InstanceConfig;
use crate::metrics::RuntimeSnapshot;
use crate::runtime::MeshRuntime;
use meshvia_types::{ErrorCode, InstanceId, MeshError};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Owns the machine-local set of Mesh instances. The manager stores handles
/// only; lifecycle state, generations and counters live in each runtime and are
/// not duplicated here.
#[derive(Debug, Default)]
pub struct InstanceManager {
    instances: Mutex<BTreeMap<InstanceId, Arc<MeshRuntime>>>,
}

impl InstanceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create(&self, config: InstanceConfig) -> Result<Arc<MeshRuntime>, MeshError> {
        let runtime = Arc::new(MeshRuntime::new(config)?);
        let instance_id = runtime.instance_id().clone();
        let mut instances = self
            .instances
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if instances.contains_key(&instance_id) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "instance id already exists",
            ));
        }
        instances.insert(instance_id, runtime.clone());
        Ok(runtime)
    }

    pub fn get(&self, instance_id: &InstanceId) -> Option<Arc<MeshRuntime>> {
        self.instances
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(instance_id)
            .cloned()
    }

    pub fn snapshots(&self) -> Vec<RuntimeSnapshot> {
        self.instances
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .map(|runtime| runtime.snapshot())
            .collect()
    }

    pub fn ids(&self) -> Vec<InstanceId> {
        self.instances
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Removing an instance always stops it first. If stop fails the handle is
    /// still removed (the runtime is then dropped, which cancels its tasks) and
    /// the error is returned so the caller cannot report a clean shutdown.
    pub async fn remove(&self, instance_id: &InstanceId) -> Result<(), MeshError> {
        let runtime = {
            let mut instances = self
                .instances
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            instances.remove(instance_id)
        };
        match runtime {
            Some(runtime) => runtime.stop().await,
            None => Ok(()),
        }
    }

    pub async fn stop_all(&self) {
        let runtimes: Vec<Arc<MeshRuntime>> = self
            .instances
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect();
        for runtime in runtimes {
            let _ = runtime.stop().await;
        }
    }
}
