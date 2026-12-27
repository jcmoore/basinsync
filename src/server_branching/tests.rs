//! Branches end to end: whole servers that share an in-process S3.
use super::*;
use crate::{
    server_auth::tests::{administered, create, grants},
    server_compaction::tests::{
        Answered, COVERED, HELD, compact, finished, prepare, progress, sent,
    },
    server_jet::tests::{PATIENCE, event, orders, request},
    server_reads::tests::read,
    server_role::tests::{Server, until, with_servers_held_at},
};
use serde_json::{Value, json};

async fn api(server: &Server, method: &str, path: &str, body: Value) -> Answered {
    let body = if body.is_null() {
        vec![]
    } else {
        body.to_string().into()
    };
    let path = format!("/api/v0{path}");
    server.ask(method, &path, "application/json", body).await?
}
async fn get(server: &Server, path: &str) -> Answered {
    api(server, "GET", path, Value::Null).await
}
async fn branch(server: &Server, destination: &str, source: &str, milestone: Value) -> Answered {
    let body = json!({ "destination": destination, "source": source, "milestone": milestone });
    api(server, "POST", "/branches", body).await
}
fn origin(source: &str, viewpoint: &str, milestone: &str, locked: bool) -> Value {
    json!({ "source": source, "viewpoint": viewpoint, "milestone": milestone, "locked": locked })
}
async fn status(server: &Server, flow: &str) -> Result<Value> {
    let (status, body) = server.status(flow).await??;
    anyhow::ensure!(status == 200, "{status} {body}");
    Ok(body)
}
async fn commits(server: &Server, flow: &str, viewpoint: u64, covers: u64) -> Result<()> {
    let (status, body) = server
        .commit_covering(flow, viewpoint, "marker", covers)
        .await??;
    anyhow::ensure!(status == 201, "{status} {body}");
    Ok(())
}
/// Wait until a compaction has gone as far as a lock lets it.
async fn held_at(server: &Server, flow: &str, asked: &str, viewpoint: &str) -> Result<()> {
    finished(server, flow, viewpoint).await?;
    let (_, body) = progress(server, flow).await?;
    let expected = json!({ "requested": asked, "viewpoint": viewpoint, "finished": viewpoint, "locked": viewpoint });
    assert_eq!(body["compaction"], expected);
    Ok(())
}

/// A branch goes on at once from inside its source's history, and that stays until the branch
/// has a marker, whoever leads. Then the compaction that waited goes on.
#[test]
fn a_branch_holds_its_source_until_its_first_marker() -> Result<()> {
    with_servers_held_at(&HELD, async |[mut one, mut two, _]| {
        prepare(&mut one, &mut two, PATIENCE * 100).await?;
        let (code, body) = branch(&two, "D", "a", json!("0x5")).await?;
        let from = origin("a", "0x2", "0x5", true);
        assert_eq!((code, &body["origin"]), (201, &from), "{body}");
        commits(&two, "a", 3, 6).await?;
        for server in [&one, &two] {
            let body = status(server, "d").await?;
            assert_eq!((&body["latest"], &body["origin"]), (&Value::Null, &from));
            let (code, body) = get(server, "/epilogue/marker?flow=a&viewpoint=0x2").await?;
            assert_eq!(code, 200, "{body}");
            let marker = &body["marker"];
            assert_eq!(
                (&marker["viewpoint"], &marker["covers"]),
                (&json!("0x2"), &json!("0x3"))
            );
            assert!(marker["url"].is_string());
            for place in [
                "flow=a&viewpoint=0x4",
                "flow=d&viewpoint=0x1",
                "flow=a&viewpoint=0x0",
            ] {
                let (code, body) = get(server, &format!("/epilogue/marker?{place}")).await?;
                assert_eq!((code, &body["error"]), (404, &json!("marker_not_found")));
            }
        }
        assert_eq!(status(&one, "a").await?["origin"], Value::Null);

        assert_eq!(compact(&two, "a", "0x3").await?.0, 202);
        held_at(&two, "a", "0x3", "0x2").await?;
        let (code, body) = get(&two, "/epilogue/marker?flow=a&viewpoint=0x1").await?;
        assert_eq!((code, &body["error"]), (404, &json!("compacted")));
        // Its own events begin at one.
        let mut client = two.client().await?;
        assert_eq!(
            client.ask(request(&[("d", 0, 0, &[7, 8])])).await?.code(),
            "ok"
        );
        let inherited = read(&client, "a", COVERED, Some(5)).await?;
        assert_eq!(inherited.events, sent(4..=5));
        assert_eq!(
            read(&client, "d", 0, None).await?.events,
            [event(7), event(8)]
        );

        // A branch of one that has no marker yet.
        let (code, body) = branch(&two, "e", "d", json!("0x1")).await?;
        if code == 422 {
            assert_eq!(body["error"], "milestone_not_found");
        }
        until("a BulkOrder", || {
            orders(&two.fake).keys().any(|key| key.contains("/d/"))
        })
        .await?;
        if code != 201 {
            let (code, body) = branch(&two, "e", "d", json!("0x1")).await?;
            assert_eq!(
                (code, &body["origin"]),
                (201, &origin("d", "0x1", "0x1", true)),
                "{body}"
            );
        }
        for covers in [1, 9] {
            let (code, body) = two.commit_covering("d", 1, "", covers).await??;
            assert_eq!((code, &body["error"]), (422, &json!("covers_too_high")));
            assert_eq!(body["latest"], "0x0");
        }
        commits(&two, "d", 1, 0).await?;
        let from = origin("a", "0x2", "0x5", false);
        assert_eq!(status(&two, "d").await?["origin"], from);
        finished(&two, "a", "0x3").await?;

        // The other goes on needing only its own source.
        commits(&two, "d", 2, 2).await?;
        assert_eq!(compact(&two, "d", "0x2").await?.0, 202);
        held_at(&two, "d", "0x2", "0x1").await?;
        one.crash();
        until("a leader", || two.leads()).await?;
        commits(&two, "e", 1, 0).await?;
        finished(&two, "d", "0x2").await?;
        let (code, body) = branch(&two, "f", "e", Value::Null).await?;
        assert_eq!(
            (code, &body["origin"]),
            (201, &origin("e", "0x1", "0x0", true)),
            "{body}"
        );
        Ok(())
    })
}

/// A branch needs all of its grants, and a point in its source that is known and still there.
#[test]
fn a_branch_begins_only_where_its_source_can_be_read() -> Result<()> {
    with_servers_held_at(&HELD, async |[mut one, mut two, _]| {
        administered(&mut [&mut one, &mut two]);
        prepare(&mut one, &mut two, PATIENCE * 100).await?;
        let own = two.key.clone();
        let all = [
            ("reader", "flow:a"),
            ("brancher", "flow:a"),
            ("writer", "flow:c"),
        ];
        for missing in 0..=all.len() {
            let mut some = all.to_vec();
            if missing < all.len() {
                some.remove(missing);
            }
            let (_, key) = create(&one, grants(&some)).await?;
            two.key = Some(key);
            let (code, body) = branch(&two, "c", "a", json!("0x3")).await?;
            assert_eq!(
                code,
                if missing < all.len() { 403 } else { 201 },
                "{missing} {body}"
            );
        }
        assert_eq!(get(&two, "/branches/locks?flow=a").await?.0, 403);
        two.key = own;
        for (destination, source, milestone, code, error) in [
            ("c", "a", json!("0x3"), 409, "flow_exists"),
            ("a", "a", json!("0x3"), 409, "flow_exists"),
            ("d", "none", json!("0x0"), 404, "flow_not_found"),
            ("d", "none", Value::Null, 404, "flow_not_found"),
            ("d", "a", json!("0x7"), 422, "milestone_not_found"),
            ("d", "a", json!(3), 400, "invalid_request"),
        ] {
            let (found, body) = branch(&two, destination, source, milestone).await?;
            assert_eq!((found, &body["error"]), (code, &json!(error)), "{body}");
        }
        // The latest there is: here a BulkOrder's, and then what a marker covers.
        let (code, body) = branch(&two, "d", "a", Value::Null).await?;
        assert_eq!(
            (code, &body["origin"]),
            (201, &origin("a", "0x2", "0x6", true)),
            "{body}"
        );
        for flow in ["c", "d"] {
            commits(&two, flow, 1, 0).await?;
        }
        commits(&two, "a", 3, 6).await?;
        assert_eq!(compact(&two, "a", "0x3").await?.0, 202);
        finished(&two, "a", "0x3").await?;
        assert!(!orders(&two.fake).keys().any(|key| key.contains("/a/")));
        for milestone in ["0x0", "0x3", "0x5"] {
            let (code, body) = branch(&two, "e", "a", json!(milestone)).await?;
            assert_eq!((code, &body["error"]), (422, &json!("compacted")), "{body}");
        }
        for (flow, milestone) in [("e", Value::Null), ("f", json!("0x6"))] {
            let (code, body) = branch(&two, flow, "a", milestone).await?;
            assert_eq!(
                (code, &body["origin"]),
                (201, &origin("a", "0x3", "0x6", true)),
                "{body}"
            );
        }
        Ok(())
    })
}

/// Whoever administers a Flow sees what holds its history. Pages have three each here.
#[test]
fn locks_and_peers_are_listed_in_pages() -> Result<()> {
    with_servers_held_at(&HELD, async |[mut one, mut two, _]| {
        administered(&mut [&mut one, &mut two]);
        prepare(&mut one, &mut two, PATIENCE * 100).await?;
        let learned = || {
            let store = two.fake.store();
            let keys = store.objects.keys();
            let events = keys.filter(|key| key.starts_with("kernelspace/jet/timeline/"));
            events.count()
        };
        let before = learned();
        for flow in ["p1", "p2", "p3", "p4", "00p"] {
            // Text that begins with a zero has another before it.
            let (code, body) = branch(&two, flow, "a", json!("0x3")).await?;
            assert_eq!(code, 201, "{body}");
        }
        for (flow, source) in [("q", "p1"), ("r", "q"), ("s", "q")] {
            let (code, body) = branch(&two, flow, source, Value::Null).await?;
            assert_eq!(
                (code, &body["origin"]),
                (201, &origin(source, "0x1", "0x0", true))
            );
        }
        let mut pages = vec![];
        let mut path = "/branches/locks?flow=a".to_owned();
        loop {
            let (code, body) = get(&one, &path).await?;
            assert_eq!(code, 200, "{body}");
            let locks = body["locks"].as_array().context("no locks")?.clone();
            assert!(locks.iter().all(|lock| {
                let created = lock["created"].as_str().unwrap();
                lock["viewpoint"] == "0x2" && lock["milestone"] == "0x3" && created.contains('T')
            }));
            pages.push(
                locks
                    .iter()
                    .map(|lock| lock["destination"].clone())
                    .collect::<Vec<_>>(),
            );
            let Some(next) = body["next"].as_str() else {
                break;
            };
            path = format!(
                "/branches/locks?flow=a&after={}",
                next.strip_prefix('0').unwrap()
            );
        }
        assert_eq!(json!(pages), json!([["00p", "p1", "p2"], ["p3", "p4"]]));

        // None of it is anything to the Jet.
        assert_eq!(learned(), before);

        for flow in ["p1", "p2", "p4"] {
            commits(&two, flow, 1, 0).await?;
        }
        let seen = [
            ("reader", "flow:p3"),
            ("reader", "flow:p1"),
            ("reader", "flow:p2"),
        ];
        let (_, key) = create(&one, grants(&seen)).await?;
        two.key = Some(key);
        let (code, body) = get(&two, "/branches/peers?flow=p3").await?;
        assert_eq!(
            (code, &body["peers"], &body["next"]),
            (200, &json!(["p1", "p2"]), &json!("p2"))
        );
        let (_, body) = get(&two, "/branches/peers?flow=p3&after=p2").await?;
        assert_eq!((&body["peers"], &body["next"]), (&json!([]), &Value::Null));
        assert_eq!(get(&two, "/branches/peers?flow=p4").await?.0, 403);
        Ok(())
    })
}
