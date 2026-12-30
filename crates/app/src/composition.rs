// SPDX-License-Identifier: GPL-3.0-or-later
//! The one place that knows which crates the app is made of.

use std::sync::Arc;

use nocue_core::ipc::ServiceClient;

use crate::parts::AppParts;

/// The real parts around a client: the one that talks to the service, or a pretend one for the demo and for tests.
pub fn parts(service: Arc<dyn ServiceClient>) -> AppParts {
    AppParts {
        service,
        profiles: Arc::new(nocue_engine::Catalog::new()),
        lighting: Arc::new(nocue_engine::Effects::new()),
        media: Arc::new(nocue_screen::Loader),
        new_screen_renderer: || Box::new(nocue_screen::Renderer::new()),
        importer: Arc::new(nocue_engine::Importer::new()),
    }
}

/// Connects by itself, and keeps trying.
pub fn service() -> Arc<dyn ServiceClient> {
    // The whole real service with simulated devices, for trying things out: `tools/fake-pc`.
    #[cfg(debug_assertions)]
    if let Ok(name) = std::env::var("NOCUE_PIPE") {
        return Arc::new(nocue_ipc::Client::without_check(&name));
    }
    Arc::new(nocue_ipc::Client::new())
}
