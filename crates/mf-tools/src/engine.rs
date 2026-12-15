//! The engine: all state shared by tool handlers.

use std::path::{Path, PathBuf};

/// Engine configuration.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub project_dir: PathBuf,
}

/// Holds the scene and configuration. Shared by all transports.
#[derive(Debug)]
pub struct Engine {
    config: EngineConfig,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Engine { config }
    }

    pub fn project_dir(&self) -> &Path {
        &self.config.project_dir
    }
}
