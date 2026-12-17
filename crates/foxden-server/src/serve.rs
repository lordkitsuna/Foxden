//! `serve`: running the HTTP service on the server's listeners.

use std::time::Duration;

use anyhow::Context;
#[cfg(unix)]
use axum::Extension;
use axum::Router;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio_util::sync::CancellationToken;

use crate::TcpConnection;
#[cfg(unix)]
use crate::UnixSocketPeer;
use crate::no_delay_listener::NoDelayListener;

/// Serves `app` on every listener until `shutdown` is cancelled and the
/// in-flight requests finish, or `grace` after the cancellation runs out.
/// TCP requests carry their `TcpConnection`; socket requests are marked
/// with `UnixSocketPeer`.
///
/// # Errors
/// A listener fails.
pub async fn serve(
    app: Router,
    tcp: TcpListener,
    #[cfg(unix)] unix: Option<UnixListener>,
    shutdown: &CancellationToken,
    grace: Duration,
) -> anyhow::Result<()> {
    let tcp_app = app
        .clone()
        .into_make_service_with_connect_info::<TcpConnection>();
    let tcp = axum::serve(NoDelayListener::new(tcp), tcp_app)
        .with_graceful_shutdown(shutdown.clone().cancelled_owned());
    let tcp = async { tcp.await.context("serving HTTP") };
    #[cfg(unix)]
    let unix = async {
        match unix {
            Some(listener) => axum::serve(listener, app.layer(Extension(UnixSocketPeer)))
                .with_graceful_shutdown(shutdown.clone().cancelled_owned())
                .await
                .context("serving the Unix socket"),
            None => Ok(()),
        }
    };
    #[cfg(not(unix))]
    let unix = async {
        drop(app);
        anyhow::Ok(())
    };
    let deadline = async {
        shutdown.cancelled().await;
        tokio::time::sleep(grace).await;
    };
    tokio::select! {
        result = async { tokio::try_join!(tcp, unix) } => result.map(|_| ()),
        () = deadline => {
            tracing::warn!("requests still running after the grace period; stopping");
            Ok(())
        }
    }
}
