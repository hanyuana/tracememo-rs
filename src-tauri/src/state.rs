use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use parking_lot::RwLock;
use tracememo_core::key_store::DpapiKeyVault;
use tracememo_core::wcdb_ffi::WcdbConnection;
use tracememo_magpie::MagpieGatewayClient;
use tracememo_memory::{CognitiveMemoryStore, RamGovernor};

pub enum DataBackend {
    Disconnected,
    Demo,
    Live(Arc<WcdbConnection>),
}

pub struct AppState {
    pub resource_root: PathBuf,
    pub app_data_dir: PathBuf,
    pub vault: DpapiKeyVault,
    pub ram: RamGovernor,
    pub memory: CognitiveMemoryStore,
    pub magpie: MagpieGatewayClient,
    pub backend: RwLock<DataBackend>,
}

impl AppState {
    pub fn initialize(resource_root: PathBuf, app_data_dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&app_data_dir)?;
        let vault = DpapiKeyVault::new(&app_data_dir)?;
        let ram = RamGovernor::new(64);
        let memory = CognitiveMemoryStore::open(&app_data_dir.join("cognitive_memory.db"))?;
        let magpie = MagpieGatewayClient::new();

        Ok(Self {
            resource_root,
            app_data_dir,
            vault,
            ram,
            memory,
            magpie,
            backend: RwLock::new(DataBackend::Disconnected),
        })
    }
}

pub fn resolve_resource_root(exe_or_cwd: Option<PathBuf>) -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(p) = exe_or_cwd {
        candidates.push(p.join("resources"));
        candidates.push(p);
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("resources"));
        if let Some(parent) = cwd.parent() {
            candidates.push(parent.join("resources"));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.join("wcdb").is_dir() || p.join("key").is_dir())
        .unwrap_or_else(|| PathBuf::from("resources"))
}
