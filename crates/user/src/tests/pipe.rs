// SPDX-License-Identifier: GPL-3.0-or-later
//! Through the real pipe, under a name of its own, with the fake service behind it.
use std::sync::{Arc, Mutex, mpsc::channel};

use nocue_core::{
    config::{NoCueConfig, ScreenConfig, ScreenFace},
    ipc::{Handler, Reply, Request, Response, ServiceClient},
    key::{Hands, KeyJobs},
    limit::Stop,
    scene::{Cue, Scene},
    state::SystemState,
    store::NoLog,
};
use nocue_hands::SceneAction;
use nocue_ipc::{Client, Server};

use super::fake::{FakeDesktop, FakeKeys, FakeService, Folder, picture, until};
use crate::{Backup, Parts, backup, lock, user::Shared};

#[derive(Default)]
struct Behind {
    service: Arc<FakeService>,
    cued: Mutex<Vec<Vec<String>>>,
}

impl Handler for Behind {
    fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply {
        self.service.answer(request, file).unwrap_or_else(|refusal| (Response::Error(refusal), None))
    }

    fn state(&self) -> Arc<SystemState> {
        Arc::default()
    }

    fn config(&self) -> Arc<NoCueConfig> {
        lock(&self.service.config).clone()
    }

    fn lend(&self, _: Arc<dyn Hands>, _: KeyJobs) {}

    fn cued(&self, _: Arc<dyn Hands>, scenes: Vec<String>) {
        lock(&self.cued).push(scenes);
    }
}

#[test]
fn everything_works_through_the_real_pipe() {
    let name = format!("noCUE.Tests.User.{}", std::process::id());
    let behind = Arc::new(Behind::default());
    let id = behind.service.add("Large.gif", picture(3, 5_000_000)).id;
    let scene = |id: &str, cues| Scene { id: id.into(), cues, ..Default::default() };
    behind.service.set(NoCueConfig {
        screen: ScreenConfig { face: ScreenFace::Image, media_id: Some(id), ..Default::default() },
        scenes: vec![scene("a", vec![Cue::Locked]), scene("b", vec![])],
        ..Default::default()
    });
    let serve = || Server::start_as(&name, behind.clone(), Arc::new(NoLog)).expect("a pipe for the test");
    let server = serve();
    let (client, desktop, keys, folder) =
        (Arc::new(Client::without_check(&name)), FakeDesktop::new(), Arc::new(FakeKeys::default()), Folder::new());
    let (actions, taken) = channel();
    let shared = Shared::start(client.clone(), desktop.clone(), Some(keys.clone()), Some(taken), None);
    let hearing = shared.clone();
    client.listen(Box::new(move |event| hearing.hear(&event)));

    until("the settings", || !lock(&desktop.watches).is_empty());
    let watch = desktop.watch();
    watch.sees(&[Cue::Locked]);
    until("the service to hear of it", || lock(&behind.cued).last().is_some_and(|on| on == &["a"]));
    actions.send(SceneAction::Choose("b".into())).unwrap();
    until("the choice", || behind.service.config().scene.id.as_deref() == Some("b"));
    let heard = keys.news();
    assert_eq!((heard.first().map(String::as_str), heard.contains(&"[a]".into())), (Some("connected"), true));

    // The service starts again, and hears at once what is up.
    drop(server);
    until("the loss", || lock(&keys.heard).iter().any(|word| word == "disconnected"));
    lock(&behind.cued).clear();
    let _server = serve();
    until("the next connection", || lock(&behind.cued).last().is_some_and(|on| on == &["a"]));

    let before = behind.service.config();
    let path = folder.0.join("all.nocue");
    let saved = backup::save(&shared, &path, &Stop::new(), &mut |_, _| {}).unwrap();
    assert_eq!((saved.pictures, saved.problems.len()), (1, 0));
    behind.service.set(NoCueConfig::default());
    lock(&behind.service.library).clear();
    let backup = Backup::open(&path, &Stop::new()).unwrap();
    assert_eq!(backup::restore(&shared, &backup, Parts::ALL, &Stop::new(), &mut |_, _| {}).unwrap().pictures, 1);
    let now = behind.service.config();
    assert_eq!(now.scenes, before.scenes);
    let library = lock(&behind.service.library);
    assert!(library.len() == 1 && library[0].1 == picture(3, 5_000_000) && now.screen.media_id.as_ref() == Some(&library[0].0.id));
    drop(library);

    shared.close();
    client.close();
}
