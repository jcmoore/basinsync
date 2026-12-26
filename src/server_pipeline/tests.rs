//! What a server's own upkeep of its Basin does, over an in-process S3.
use super::*;
use crate::{
    fake_s3::Kind,
    server_jet::tests::{Action, orders, request},
    server_role::tests::{Server, until, with_servers, with_servers_held_at},
};
use serde_json::{Value, json};

/// Reserve one node with one retainer. The path of its object, or why there is none.
async fn reserve(server: &Server, retainer: Value) -> Result<Result<String, String>> {
    let node = json!({ "roots": [0], "auth": [0, 0, "0*"], "length": 0, "edges": [] });
    let body = json!({ "retainers": [retainer], "nodes": [node] }).to_string();
    let path = "/api/v0/userspace/heap/reserve";
    let asked = server.ask("POST", path, "application/json", body.into());
    let (status, body) = asked.await??;
    anyhow::ensure!(status == 200, "{status} {body}");
    let url = body["results"]["0"]["actions"]["read"]["url"].as_str();
    Ok(match url {
        Some(url) => Ok(url.split('?').next().unwrap().to_owned()),
        None => {
            let refused = body["retainers"]["0"]["code"].as_str();
            let refused = refused.or(body["errors"]["0"]["code"].as_str());
            Err(refused.context("no answer for the node")?.to_owned())
        }
    })
}

/// A commit covers only events that a BulkOrder in the bucket has, however the Jet is
/// doing, and no fewer than the marker before it. It ends no lease.
#[test]
fn a_marker_covers_what_is_archived_and_no_less_than_the_one_before() -> Result<()> {
    with_servers_held_at(&["userspace/flows/"], async |[mut one, _two, _three]| {
        one.settings.cleanup.interval = Duration::from_millis(5);
        one.settings.flow_order_max_age = Duration::from_millis(5);
        one.start().await?;
        let lease = json!([0, "lease", { "flow": "a", "strength": "0*" }]);
        let leased = reserve(&one, lease.clone()).await?;
        assert!(leased.is_ok(), "{leased:?}");
        one.when(move |held| {
            match held.kind == Kind::PutNew
                && held.key.contains("/a/")
                && held.key.contains("/analogue/")
            {
                true => Action::Hold,
                false => Action::Serve,
            }
        });
        let mut client = one.client().await?;
        let sent = client.ask(request(&[("a", 0, 0, &[1, 2])])).await?;
        assert_eq!(sent.code(), "ok");
        let order = one.held().await;
        let refused = async |covers: u64, latest: &str| -> Result<()> {
            let (status, body) = one.commit_covering("a", 2, "", covers).await??;
            assert_eq!((status, &body["error"]), (422, &json!("covers_too_high")));
            assert_eq!(body["latest"], latest);
            Ok(())
        };
        refused(1, "0x0").await?;
        refused(2, "0x0").await?;
        let (key, upload) = (order.key.clone(), vec![0]);
        order.serve();
        until("a BulkOrder", || orders(&one.fake).len() == 1).await?;
        // Some stores list what is still being uploaded, here before what is there.
        one.fake
            .store()
            .place(key[..key.len() - 1].to_owned(), upload);
        refused(3, "0x2").await?;
        let (status, body) = one.commit_covering("a", 2, "", 2).await??;
        assert_eq!(status, 201, "{body}");
        one.serve();
        let latest = async |server: &Server| -> Result<Value> {
            let (status, body) = server.status("a").await??;
            anyhow::ensure!(status == 200, "{status} {body}");
            let latest = &body["latest"];
            Ok(json!([latest["viewpoint"], latest["covers"]]))
        };
        assert_eq!(latest(&one).await?, json!(["0x2", "0x2"]));
        one.crash();
        one.serve();
        one.start().await?;
        let (status, body) = one.commit_covering("a", 3, "", 1).await??;
        assert_eq!((status, &body["error"]), (422, &json!("covers_too_low")));
        assert_eq!(body["covers"], "0x2");
        assert_eq!(latest(&one).await?, json!(["0x2", "0x2"]));
        let (status, body) = one.commit_covering("a", 3, "", 2).await??;
        assert_eq!(status, 201, "{body}");
        assert_eq!(latest(&one).await?, json!(["0x3", "0x2"]));
        let committed = one.milestone();
        until("a sweep", || one.milestone() > committed).await?;
        assert_eq!(reserve(&one, lease).await?, leased);
        Ok(())
    })
}

/// A marker covers what any server has archived, whatever the Basin's leader knows of the
/// Jet, and any event of a BulkOrder. The ones before it need none for as long as it covers
/// no more.
#[test]
fn a_marker_covers_what_another_server_archived() -> Result<()> {
    with_servers(async |[mut one, mut two, _]| {
        for server in [&mut one, &mut two] {
            server.settings.flow_order_max_age = Duration::from_millis(5);
        }
        one.start().await?;
        one.commits("first").await?;
        two.start().await?;
        until("a follower", || two.follows()).await?;
        let events = Reservoir::Jet.timeline();
        one.when(move |held| match held.key.starts_with(&events) {
            true => Action::Hold,
            false => Action::Serve,
        });
        let mut client = two.client().await?;
        for n in 0..3 {
            let last = 2 * n;
            let sent = client
                .ask(request(&[("a", last, last, &[last + 1, last + 2])]))
                .await?;
            assert_eq!(sent.code(), "ok");
            until("a BulkOrder", || orders(&two.fake).len() as u64 == n + 1).await?;
            for (at, covers) in [last, last + 1].into_iter().enumerate() {
                let viewpoint = last + at as u64 + 2;
                let (status, body) = two.commit_covering("a", viewpoint, "", last + 3).await??;
                assert_eq!((status, &body["error"]), (422, &json!("covers_too_high")));
                assert_eq!(body["latest"], format!("0x{:x}", last + 2));
                let (status, body) = two.commit_covering("a", viewpoint, "", covers).await??;
                assert_eq!(status, 201, "{body}");
            }
        }
        Ok(())
    })
}
