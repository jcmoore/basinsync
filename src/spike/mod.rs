//! A storage spike: measurements only.
pub mod bench;
pub mod codec;
pub mod image;
pub mod kv;
pub mod net;
pub mod plain;
pub mod run;
pub mod zset;
#[cfg(test)]
pub mod shadow;
use std::{cell::RefCell, collections::BTreeMap, path::Path, time::Instant};
thread_local!(static SPANS: RefCell<BTreeMap<&'static str, u128>> = const { RefCell::new(BTreeMap::new()) });
pub struct Span(&'static str, Instant);
pub fn span(name: &'static str) -> Span {
    Span(name, Instant::now())
}
impl Drop for Span {
    fn drop(&mut self) {
        SPANS.with_borrow_mut(|s| *s.entry(self.0).or_default() += self.1.elapsed().as_nanos());
    }
}
pub fn take() -> BTreeMap<&'static str, u128> {
    SPANS.take()
}
pub fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(&args[1]);
    match args[0].as_str() {
        "record" => run::record(dir, args[2].parse()?),
        "replay" => run::replay(dir, &args[2]),
        "zset-check" => zset::check(dir, &args[2], args[3].parse()?, args[4].parse()?),
        "zset-sizes" => zset::sizes(dir),
        "zset-follow" => zset::follow(dir, &args[2]),
        "zset-digests" => zset::digests(dir),
        "wide" => run::wide(dir),
        "undo" => plain::undo(dir, &args[2], args[3].parse()?, args[4].parse()?),
        "hold" => plain::hold(dir, &args[2], args[3] == "held", args[4].parse()?),
        "disk" => plain::disk(dir, &args[2], args[3].parse()?),
        "net" => net::ranges(dir, &args[2], args[3].parse()?, args[4].parse()?, args[5].parse()?),
        "net-sizes" => net::sizes(dir),
        "net-bug" => net::bug(dir, &args[2]),
        "levels" => net::levels(dir, args[2].parse()?, args[3].parse()?),
        "recover" => net::recover(dir, &args[2], &args[3]),
        "reads" => bench::reads(dir),
        "readers" => bench::readers(dir),
        "forks" => bench::forks(dir),
        "backups" => bench::backups(dir),
        "image-sizes" => image::sizes(dir, args[2].parse()?),
        "entry-sizes" => image::entry_sizes(dir, args[2].parse()?, args[3].parse()?),
        "page-sizes" => image::page_sizes(dir, args[2].parse()?, &args[3]),
        "head" => image::head(dir, args[2].parse()?, args[3].parse()?, &args[4], args[5].parse()?),
        "whole" => image::whole(dir, args[2].parse()?, args[3].parse()?),
        "turso-sizes" => image::turso_sizes(dir, args[2].parse()?),
        "image-recover" => image::recover(dir, &args[2], args[3].parse()?, &args[4], args[5].parse()?, args[6] == "eager"),
        "export" => image::export(dir, Path::new(&args[2])),
        "same" => bench::same(dir),
        other => anyhow::bail!("no command {other}"),
    }
}
