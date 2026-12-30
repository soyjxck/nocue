// SPDX-License-Identifier: GPL-3.0-or-later
//! The app, its threads, the real client, the real pipe and the real server. Only the service behind them is a pretend one.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use nocue_core::{
    config::NoCueConfig,
    ipc::{Handler, Reply, Request, Response, ServiceClient},
    key::{Hands, KeyJobs},
    state::SystemState,
    store::Log,
};
use nocue_window::{HomeData, Page, ScreenData, ShellData, StageData};
use slint::{ComponentHandle, Model};

use crate::{
    app::{App, Clock},
    composition,
    demo::{
        DemoDesk,
        data::PICTURES,
        service::{Case, DemoService, Pc},
    },
    desktop::{Looks, local_time},
    headless,
    logic::session::Link,
    mail::Mail,
    now,
    runtime::Ui,
};

struct Behind(Arc<DemoService>);

impl Handler for Behind {
    fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply {
        self.0.call(request, file).unwrap_or_else(|reason| (Response::Error(reason), None))
    }

    fn state(&self) -> Arc<SystemState> {
        self.0.state()
    }

    fn config(&self) -> Arc<NoCueConfig> {
        self.0.config()
    }

    fn lend(&self, _: Arc<dyn Hands>, _: KeyJobs) {}

    fn cued(&self, _: Arc<dyn Hands>, _: Vec<String>) {}
}

struct Quiet;

impl Log for Quiet {
    fn event(&self, _: &str) {}
    fn problem(&self, _: &str) {}
    fn keep_out(&self, _: &str) {}
    fn recent(&self) -> String {
        String::new()
    }
    fn finish(&self, _: Duration) {}
}

#[test]
fn the_app_works_through_the_real_pipe() {
    headless::install().expect("the first window on this thread");
    let name = format!("noCUE.Tests.App.{}", std::process::id());
    let service = Arc::new(DemoService::on(Pc::Small, Case::Normal));
    let serve = || nocue_ipc::Server::start_as(&name, Arc::new(Behind(service.clone())), Arc::new(Quiet)).expect("a pipe for the test");
    let server = serve();

    let client: Arc<dyn ServiceClient> = Arc::new(nocue_ipc::Client::without_check(&name));
    let mail = Mail::new(|| {});
    let clock = Clock { now, wall: local_time };
    let folder = super::Folder::new("pipe");
    let desk = DemoDesk { files: vec![folder.write(PICTURES[2].0, PICTURES[2].1)], ..Default::default() };
    let app = App::new(composition::parts(client.clone()), Arc::new(desk), mail.clone(), clock, Looks::default());
    let ui = Ui::new(app);
    client.listen(Box::new(move |event| mail.post(move |app| app.on_event(event))));
    let window = ui.make_window().expect("a window in memory");
    let wait_for = |what: &str, is_done: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !is_done() {
            assert!(start.elapsed() < Duration::from_secs(20), "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(5));
            ui.settle();
        }
    };

    let (shell, home, screen) = (window.global::<ShellData>(), window.global::<HomeData>(), window.global::<ScreenData>());
    let stage = window.global::<StageData>();
    wait_for("the connection", &|| shell.get_can_change());
    wait_for("the first readings", &|| stage.get_parts().iter().filter(|p| !p.key.is_empty()).count() == 7);

    home.invoke_choose_profile("quiet".into());
    wait_for("the change to be stored", &|| service.config().cooling.active_profile_id == "quiet");

    // A refusal comes back as one, in the words of the service.
    service.refuse(Some("Not today."));
    home.invoke_choose_profile("max".into());
    wait_for("the refusal", &|| shell.get_notice() == "That change wasn't saved. Not today.");
    service.refuse(None);

    // A picture goes there, comes back, and is drawn.
    shell.invoke_open(Page::Screen);
    screen.invoke_add();
    wait_for("the picture", &|| screen.get_pictures().row_data(0).is_some_and(|p| p.has_thumbnail) && !screen.get_is_loading());
    assert_eq!(service.config().screen.media_id.as_deref(), Some(format!("{:032x}", 1).as_str()));

    // The service restarts: the app notices, waits and carries on.
    drop(server);
    wait_for("the loss to be noticed", &|| ui.with(|app| app.core.session.link()) == Link::Reconnecting);
    assert!(!shell.get_can_change() && shell.get_has_banner());
    let _server = serve();
    wait_for("the second connection", &|| shell.get_can_change());
    client.close();
}
