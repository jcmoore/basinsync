//! What a server's own upkeep of its Basin does, over an in-process S3.
use super::*;
use crate::{
    fake_s3::Kind,
    server_jet::tests::{Action, request},
    server_role::tests::{Server, until, with_servers},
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

/// A commit covers only events that are published, in a BulkOrder or not, and no fewer than
/// the marker before it. It ends no lease.
#[test]
fn a_marker_covers_what_is_there_and_no_less_than_the_one_before() -> Result<()> {
    with_servers(async |[mut one, _two, _three]| {
        one.settings.cleanup.interval = Duration::from_millis(5);
        one.start().await?;
        let lease = json!([0, "lease", { "flow": "a", "strength": "0*" }]);
        let leased = reserve(&one, lease.clone()).await?;
        assert!(leased.is_ok(), "{leased:?}");
        let events = Reservoir::Jet.timeline();
        one.when(
            move |held| match held.kind == Kind::PutNew && held.key.starts_with(&events) {
                true => Action::Hold,
                false => Action::Serve,
            },
        );
        let mut client = one.client().await?;
        client.send(request(&[("a", 0, 0, &[1, 2])])).await?;
        let event = one.held().await;
        let (status, body) = one.commit_covering("a", 2, "", 2).await??;
        assert_eq!((status, &body["error"]), (422, &json!("covers_too_high")));
        assert_eq!(body["latest"], "0x0");
        one.serve();
        event.serve();
        assert_eq!(client.answer().await?.context("no answer")?.code(), "ok");
        let (status, body) = one.commit_covering("a", 2, "", 3).await??;
        assert_eq!((status, &body["latest"]), (422, &json!("0x2")), "{body}");
        let (status, body) = one.commit_covering("a", 2, "", 2).await??;
        assert_eq!(status, 201, "{body}");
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

/// Whoever was told that an event is published may cover it at once, even if the Basin's
/// leader has not heard of it, or still thinks that it leads the Jet too.
#[test]
fn a_marker_covers_what_another_server_published() -> Result<()> {
    with_servers(async |[mut one, mut two, _]| {
        one.start().await?;
        one.commits("first").await?;
        two.start().await?;
        until("a follower", || two.follows()).await?;
        let mut client = two.client().await?;
        for n in 1..=5 {
            let answer = client.ask(request(&[("a", n - 1, n - 1, &[n])])).await?;
            assert_eq!(answer.code(), "ok");
            let viewpoint = n + 1;
            let (status, body) = two.commit_covering("a", viewpoint, "", n + 1).await??;
            assert_eq!((status, &body["error"]), (422, &json!("covers_too_high")));
            assert_eq!(body["latest"], format!("0x{n:x}"));
            let (status, body) = two.commit_covering("a", viewpoint, "", n).await??;
            assert_eq!(status, 201, "{body}");
        }
        Ok(())
    })
}
