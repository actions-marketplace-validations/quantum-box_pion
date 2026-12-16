//! Measurements for one indexed production function.
use crate::source::facts::Visibility;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    #[serde(skip)]
    pub declaration: std::ops::Range<usize>,
    pub identity: String,
    pub body: String,
    pub size: usize,
    pub visibility: Visibility,
    pub complexity: usize,
    /// Number of distinct static witnesses, capped at two.
    pub tests: usize,
    pub dependents: usize,
    pub observed: Option<usize>,
    pub survivors: usize,
}
