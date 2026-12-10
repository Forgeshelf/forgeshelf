//! Every shelf under /s/{slug}/{format}, and /apt, /rpm, /fdroid as
//! aliases of the default ones.

mod common;

use std::sync::Arc;

use actix_web::test;
use chrono::Utc;
use shelf_core::model::{Channel, ShelfFormat, Visibility};
use shelf_core::repository::{EnvironmentRepository, ShelfRepository};
use shelf_core::shelf::ShelfInput;

async fn status(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    uri: &str,
) -> u16 {
    test::call_service(app, test::TestRequest::get().uri(uri).to_request())
        .await
        .status()
        .as_u16()
}

#[actix_web::test]
async fn shelves_answer_under_their_slug_and_defaults_under_aliases() {
    let repo = common::repo().await;
    let input = || ShelfInput {
        name: "Team".into(),
        visibility: Visibility::Public,
        auto_include: true,
        source_ids: vec![],
    };
    for format in ShelfFormat::ALL.iter().copied() {
        repo.create_shelf(format, "team", input()).await.unwrap();
    }
    // The default shelves of the formats added later start private.
    for format in [
        ShelfFormat::Alpine,
        ShelfFormat::Arch,
        ShelfFormat::AppImage,
    ] {
        let shelf = repo.find_shelf(format, "default").await.unwrap().unwrap();
        assert_eq!(shelf.visibility, Visibility::Private, "{format:?}");
        repo.set_shelf_visibility(shelf.id, Visibility::Public)
            .await
            .unwrap();
    }
    let key = common::test_key();
    let publisher = shelf_sync::Publisher::new(Arc::new(repo.clone()), key.signer)
        .with_jar_signer(key.jar)
        .with_public_url(Some("https://pkg.example".into()));
    publisher.publish_all(Utc::now()).await.unwrap();
    let team_apt = repo
        .find_shelf(ShelfFormat::Apt, "team")
        .await
        .unwrap()
        .unwrap();
    let env = repo
        .create_environment(team_apt.id, "prod", Channel::Stable)
        .await
        .unwrap();
    publisher
        .promote(&team_apt, &env, None, Utc::now())
        .await
        .unwrap();
    let app = common::app(repo).await;

    for uri in [
        // Aliases of the default shelves.
        "/apt/dists/stable/InRelease",
        "/rpm/stable/repodata/repomd.xml",
        "/fdroid/repo/entry.jar",
        "/alpine/stable/x86_64/APKINDEX.tar.gz",
        "/arch/stable/x86_64/forgeshelf.db",
        "/arch/stable/x86_64/forgeshelf.db.sig",
        "/appimage/stable/index.json",
        "/s/default/apt/dists/stable/InRelease",
        // Another shelf of each format.
        "/s/team/apt/dists/stable/InRelease",
        "/s/team/apt/dists/prerelease/Release",
        "/s/team/apt/public.key",
        "/s/team/rpm/stable/repodata/repomd.xml",
        "/s/team/rpm/prerelease/repodata/repomd.xml.asc",
        "/s/team/rpm/public.key",
        "/s/team/fdroid/repo/entry.jar",
        "/s/team/fdroid/prerelease/repo/index-v1.jar",
        "/s/team/alpine/prerelease/aarch64/APKINDEX.tar.gz",
        "/s/team/arch/stable/aarch64/forgeshelf.db",
        "/s/team/appimage/prerelease/index.json",
        "/s/team/appimage/stable/latest.json",
        // Its environments.
        "/s/team/apt/dists/prod/InRelease",
    ] {
        assert_eq!(status(&app, uri).await, 200, "{uri}");
    }
    for uri in [
        "/s/nothing/apt/dists/stable/InRelease",
        "/s/team/deb/dists/stable/InRelease",
        "/s/team/apt/dists/staging/InRelease",
        "/s/team/apt/pool/aa/aaaa/x.deb",
    ] {
        assert_eq!(status(&app, uri).await, 404, "{uri}");
    }
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/s/team/fdroid/repo/index-v2.json")
            .to_request(),
    )
    .await;
    let index: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(
        index["repo"]["address"],
        "https://pkg.example/s/team/fdroid/repo"
    );
}
