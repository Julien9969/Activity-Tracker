use crate::database::database::{get_db};
use duckdb::{params, Connection, Result};
use tracing::{debug, info, warn};

