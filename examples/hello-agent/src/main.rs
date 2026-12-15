//! # `hello-agent`
//!
//! The smallest useful Rust Oxide program. It:
//!
//! 1. Boots an in-memory kernel.
//! 2. Registers a custom module called `greeter` that knows how to respond
//!    to `Ping` commands.
//! 3. Subscribes a watcher to the bus so we can see traffic.
//! 4. Sends a `Ping`, observes the resulting `ModuleStarted` and `Pong`
//!    events.
//! 5. Stops cleanly.
//!
//! Run with: `cargo run -p hello-agent`.

use async_trait::async_trait;
use oxide_k::bus::{Capability, Command, Event, Message, MessageBus};
use oxide_k::module::{Module, ModuleKind, ModuleMetadata};
use oxide_k::{Kernel, Result};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tracing::{info, Level};

/// Custom module — responds to `Command::Ping` with `Event::Pong { from: "greeter" }`.
struct GreeterModule {
    listener: Mutex<Option<JoinHandle<()>>>,
}

impl GreeterModule {
    fn new() -> Self {
        Self {
            listener: Mutex::new(None),
        }
    }
}

#[async_trait]
impl Module for GreeterModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: "greeter".into(),
            name: "Greeter".into(),
            version: "0.1.0".into(),
            kind: ModuleKind::Native,
            description: Some("Says hello when pinged.".into()),
        }
    }

    async fn init(&mut self, bus: MessageBus) -> Result<()> {
        let mut sub = bus.subscribe().await;
        let bus_emit = bus.clone();
        let handle = tokio::spawn(async move {
            while let Some(env) = sub.receiver.recv().await {
                if let Message::Command(Command::Ping) = env.message {
                    info!("greeter heard a Ping from {} — replying", env.source);
                    let _ = bus_emit
                        .emit_event(
                            "greeter",
                            Event::Pong {
                                from: "greeter".into(),
                            },
                        )
                        .await;
                }
            }
        });
        *self.listener.lock().await = Some(handle);
        Ok(())
    }

    async fn start(&mut self) -> Result<()> {
        Ok(())
    }

    async fn stop(&mut self) -> Result<()> {
        if let Some(h) = self.listener.lock().await.take() {
            h.abort();
        }
        Ok(())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_target(false)
        .init();

    info!("booting kernel…");
    let kernel = Kernel::in_memory().await?;
    let mut watcher = kernel.bus().subscribe().await;

    info!("registering greeter module…");
    kernel
        .modules()
        .register_native(GreeterModule::new())
        .await?;
    kernel.modules().init("greeter").await?;
    kernel.modules().start("greeter").await?;

    // The kernel bus is guarded: get a bus for `main` that may send pings.
    info!("sending Ping from main…");
    let main_bus = kernel.client_bus("main", [Capability::new("@ping")]).await;
    main_bus.send_command("main", Command::Ping).await?;

    // Drain a handful of envelopes so we can see the round trip.
    for _ in 0..5 {
        match tokio::time::timeout(
            std::time::Duration::from_millis(400),
            watcher.receiver.recv(),
        )
        .await
        {
            Ok(Some(env)) => match env.message {
                Message::Event(Event::ModuleStarted { module_id }) => {
                    info!("event: ModuleStarted {{ module_id: {module_id} }}")
                }
                Message::Event(Event::Pong { from }) => {
                    info!("event: Pong from {from} — agent loop works")
                }
                Message::Command(Command::Ping) => info!("command: Ping observed in flight"),
                other => info!("other envelope: {other:?}"),
            },
            _ => break,
        }
    }

    info!("stopping greeter…");
    kernel.modules().stop("greeter").await?;
    info!("done.");
    Ok(())
}
