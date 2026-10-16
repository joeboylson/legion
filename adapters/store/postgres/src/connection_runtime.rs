//! The runtime that drives a database's connection, apart from whatever
//! thread asks for a query. The Store trait is synchronous and legiond calls
//! it from its own tokio threads too, where starting or blocking on another
//! runtime panics. So the connection lives on this runtime, a client's
//! requests only pass it messages, and a caller waits with a plain executor
//! that never enters tokio.

use std::future::Future;

use tokio::runtime::{Builder, Runtime};

const CONNECTION_THREAD_NAME: &str = "legion-postgres";
/// The connection only waits on the network, so one thread drives it.
const CONNECTION_THREAD_COUNT: usize = 1;

pub struct ConnectionRuntime {
    /// Taken only when it closes.
    runtime: Option<Runtime>,
}

/// Blocks this thread until `work` is done, on any thread, inside tokio or not.
pub fn wait_for<T>(work: impl Future<Output = T>) -> T {
    futures_executor::block_on(work)
}

impl ConnectionRuntime {
    pub fn start() -> Result<ConnectionRuntime, String> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(CONNECTION_THREAD_COUNT)
            .thread_name(CONNECTION_THREAD_NAME)
            .enable_all()
            .build()
            .map_err(|error| format!("can't start the postgres connection's runtime: {error}"))?;
        Ok(ConnectionRuntime { runtime: Some(runtime) })
    }

    /// Runs `work` on this runtime, where it may reach the network, and waits for it.
    pub fn run<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> Result<T, String> {
        let Some(runtime) = &self.runtime else { return Err("the postgres connection is closed".into()) };
        wait_for(runtime.spawn(work)).map_err(|error| format!("postgres connection: {error}"))
    }
}

impl Drop for ConnectionRuntime {
    /// Dropping a runtime the usual way blocks, which panics on a tokio thread.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
