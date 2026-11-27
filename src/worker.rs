//! Async backend worker: receives `Command`s from the UI, performs I/O in
//! spawned tasks and sends back `Event`s.

use crate::auth::{self, ARM_RESOURCE, CliToken, INSIGHTS_RESOURCE};
use crate::azure;
use crate::model::{AppInsights, QueryResult, Subscription};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Rows,
    Timeline,
    Facet,
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Command {
    Discover,
    Query {
        tab: usize,
        seq: u64,
        purpose: Purpose,
        app: AppInsights,
        kql: String,
        timespan: String,
    },
}

#[derive(Debug)]
pub enum Event {
    User(String),
    Subscriptions(usize),
    Components {
        sub: Subscription,
        result: Result<Vec<AppInsights>, String>,
    },
    DiscoverFailed(String),
    QueryDone {
        tab: usize,
        seq: u64,
        purpose: Purpose,
        result: Result<QueryResult, String>,
        elapsed: Duration,
    },
}

struct Ctx {
    http: reqwest::Client,
    tokens: Mutex<HashMap<(String, String), CliToken>>,
    busy: Arc<AtomicUsize>,
    tx: UnboundedSender<Event>,
}

/// Decrements the busy counter when a task ends (even on panic).
struct BusyGuard(Arc<AtomicUsize>);
impl BusyGuard {
    fn new(b: &Arc<AtomicUsize>) -> Self {
        b.fetch_add(1, Ordering::SeqCst);
        Self(b.clone())
    }
}
impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Ctx {
    async fn token(&self, resource: &str, tenant: &str) -> Result<String> {
        // Held across the fetch so concurrent requests don't spawn duplicate `az` calls.
        let mut cache = self.tokens.lock().await;
        let key = (resource.to_string(), tenant.to_string());
        if let Some(t) = cache.get(&key).filter(|t| t.is_fresh()) {
            return Ok(t.token.clone());
        }
        let t = auth::get_access_token(resource, Some(tenant)).await?;
        let token = t.token.clone();
        cache.insert(key, t);
        Ok(token)
    }

    fn send(&self, ev: Event) {
        let _ = self.tx.send(ev);
    }
}

pub async fn run(
    mut rx: UnboundedReceiver<Command>,
    tx: UnboundedSender<Event>,
    busy: Arc<AtomicUsize>,
) {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .user_agent(concat!("az-insights/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("failed to build HTTP client");
    let ctx = Arc::new(Ctx {
        http,
        tokens: Mutex::new(HashMap::new()),
        busy,
        tx,
    });
    while let Some(cmd) = rx.recv().await {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _g = BusyGuard::new(&ctx.busy);
            handle(ctx.clone(), cmd).await;
        });
    }
}

async fn handle(ctx: Arc<Ctx>, cmd: Command) {
    match cmd {
        Command::Discover => discover(ctx).await,
        Command::Query {
            tab,
            seq,
            purpose,
            app,
            kql,
            timespan,
        } => {
            let start = Instant::now();
            let result = async {
                let token = ctx.token(INSIGHTS_RESOURCE, &app.tenant_id).await?;
                azure::query(&ctx.http, &token, &app.app_id, &kql, &timespan).await
            }
            .await
            .map_err(|e| format!("{e:#}"));
            ctx.send(Event::QueryDone {
                tab,
                seq,
                purpose,
                result,
                elapsed: start.elapsed(),
            });
        }
    }
}

async fn discover(ctx: Arc<Ctx>) {
    match auth::current_user().await {
        Ok(u) => ctx.send(Event::User(u)),
        Err(e) => {
            ctx.send(Event::DiscoverFailed(format!("{e:#} — run `az login`")));
            return;
        }
    }
    let subs = match auth::list_subscriptions().await {
        Ok(s) => s,
        Err(e) => {
            ctx.send(Event::DiscoverFailed(format!("{e:#}")));
            return;
        }
    };
    ctx.send(Event::Subscriptions(subs.len()));
    for sub in subs {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _g = BusyGuard::new(&ctx.busy);
            let result = async {
                let token = ctx.token(ARM_RESOURCE, &sub.tenant_id).await?;
                azure::list_components(&ctx.http, &token, &sub).await
            }
            .await
            .map_err(|e| format!("{e:#}"));
            ctx.send(Event::Components { sub, result });
        });
    }
}
