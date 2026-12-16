#![forbid(unsafe_code)]

pub mod error;
pub mod listen;
pub mod real;
pub mod supervisor;
pub mod traits;

pub use error::{DownloadError, ExitReason, SpawnFailureReason};
pub use listen::Listen;
pub use real::{kill_process_group, SystemClock, TokioChild, TokioProcessSpawner};
pub use supervisor::{
    backoff_for, transition, Action, Elapsed, ErrorTag, Event, KillSignal, PoolState, StopProtocol,
    SupervisorPolicy,
};
pub use traits::{ChildHandle, Clock, Downloader, HealthProbe, ProcessSpawner};

const _: () = {
    const fn assert_send_static<T: Send + Sync + 'static>() {}
    assert_send_static::<TokioProcessSpawner>();
    assert_send_static::<SystemClock>();
};
