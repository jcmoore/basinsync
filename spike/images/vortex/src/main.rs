//! Vortex files of basinsync's rows: as the base of a backup, and as single events.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, sync::Arc, time::Instant};
use vortex::{
    VortexSessionDefault,
    array::{ArrayRef, IntoArray, VortexSessionExecute, arrays::{PrimitiveArray, StructArray, VarBinViewArray, struct_::StructArrayExt}, stream::ArrayStreamExt},
    buffer::ByteBufferMut,
    compressor::BtrBlocksCompressorBuilder,
    expr::{and, col, eq, lit},
    file::{OpenOptionsSessionExt, WriteOptionsSessionExt, WriteStrategyBuilder},
    session::VortexSession,
};

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}
fn take<'a>(b: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (a, rest) = b.split_at(n);
    *b = rest;
    a
}
fn number(b: &mut &[u8]) -> usize {
    u32::from_le_bytes(take(b, 4).try_into().unwrap()) as usize
}
fn vals(b: &mut &[u8], n: usize) -> Result<Vec<Val>> {
    (0..n)
        .map(|_| {
            let tag = take(b, 1)[0];
            let n = number(b);
            let bytes = take(b, n);
            Ok(match tag {
                0 => Val::Null,
                1 => Val::Int(i64::from_le_bytes(bytes.try_into()?)),
                2 => Val::Text(String::from_utf8(bytes.into())?),
                _ => Val::Blob(bytes.into()),
            })
        })
        .collect()
}
type Rows = Vec<Vec<Val>>;
/// A column as Vortex has it. One with only nulls is text.
fn column(rows: &[Vec<Val>], n: usize) -> ArrayRef {
    let kind = rows.iter().map(|r| &r[n]).find(|v| **v != Val::Null);
    match kind {
        Some(Val::Int(_)) => PrimitiveArray::from_option_iter(rows.iter().map(|r| match r[n] {
            Val::Int(i) => Some(i),
            _ => None,
        }))
        .into_array(),
        Some(Val::Blob(_)) => VarBinViewArray::from_iter_nullable_bin(rows.iter().map(|r| match &r[n] {
            Val::Blob(b) => Some(b.as_slice()),
            _ => None,
        }))
        .into_array(),
        _ => VarBinViewArray::from_iter_nullable_str(rows.iter().map(|r| match &r[n] {
            Val::Text(s) => Some(s.as_str()),
            _ => None,
        }))
        .into_array(),
    }
}
fn table(names: &[String], rows: &[Vec<Val>]) -> Result<ArrayRef> {
    let columns = names.iter().enumerate().map(|(n, name)| (name.as_str(), column(rows, n)));
    Ok(StructArray::try_from_iter(columns)?.into_array())
}

#[tokio::main]
async fn main() -> Result<()> {
    let dir = std::env::args().nth(1).context("a directory")?;
    let session = VortexSession::default();
    let info: Value = serde_json::from_slice(&fs::read(format!("{dir}/tables.json"))?)?;
    let names = |t: u8| -> Vec<String> {
        info[t.to_string()]["cols"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().into()).collect()
    };
    let key = |t: u8| -> Vec<usize> {
        info[t.to_string()]["pk"].as_array().unwrap().iter().map(|c| c.as_u64().unwrap() as usize).collect()
    };
    let bytes = fs::read(format!("{dir}/rows.bin"))?;
    let mut tables = BTreeMap::<u8, Rows>::new();
    let mut b = bytes.as_slice();
    while !b.is_empty() {
        let head = take(&mut b, 2);
        tables.entry(head[0]).or_default().push(vals(&mut b, head[1] as usize)?);
    }
    let count: usize = tables.values().map(Vec::len).sum();
    for compact in [false, true] {
        let options = || {
            let builder = BtrBlocksCompressorBuilder::from_session(&session);
            let builder = if compact { builder.with_compact() } else { builder };
            let strategy = WriteStrategyBuilder::from_session(&session).with_btrblocks_builder(builder).build();
            session.write_options().with_strategy(strategy)
        };
        let mut files = BTreeMap::new();
        let start = Instant::now();
        for (t, rows) in &tables {
            let mut out = ByteBufferMut::empty();
            options().write(&mut out, table(&names(*t), rows)?.to_array_stream()).await?;
            files.insert(*t, out.freeze());
        }
        let wrote = start.elapsed();
        let size: usize = files.values().map(|f| f.len()).sum();
        let mut read = vec![];
        for _ in 0..5 {
            let start = Instant::now();
            let mut rows = 0;
            for (t, file) in &files {
                let array = session.open_options().open_buffer(file.clone())?.scan()?.into_array_stream()?.read_all().await?;
                // Decoded, as whoever loads the rows needs them.
                let array: StructArray = array.execute(&mut session.create_execution_ctx())?;
                for field in (0..names(*t).len()).map(|n| array.unmasked_field(n)) {
                    std::hint::black_box(field.clone().execute::<vortex::array::Canonical>(&mut session.create_execution_ctx())?);
                }
                rows += array.into_array().len();
            }
            ensure!(rows == count);
            read.push(start.elapsed().as_secs_f64() * 1e3);
        }
        read.sort_by(f64::total_cmp);
        // One row by its key, of the largest tables, with the file kept open.
        let mut finds = vec![];
        for t in [2u8, 11, 18] {
            let (rows, names, key) = (&tables[&t], names(t), key(t));
            let file = session.open_options().open_buffer(files[&t].clone())?;
            for i in 0..100usize {
                let row = &rows[i * 7919 % rows.len()];
                let start = Instant::now();
                let parts = key.iter().map(|n| {
                    let Val::Text(text) = &row[*n] else { unreachable!() };
                    eq(col(names[*n].as_str()), lit(text.as_str()))
                });
                let filter = parts.reduce(and).unwrap().bind(file.dtype())?.optimize_recursive()?;
                let found = file.scan()?.with_filter(filter).into_array_stream()?.read_all().await?;
                ensure!(found.len() == 1, "{} rows", found.len());
                finds.push(start.elapsed().as_secs_f64() * 1e6);
            }
        }
        finds.sort_by(f64::total_cmp);
        println!("{}", json!({"what": "base", "compact": compact, "rows": count, "files": files.len(), "bytes": size,
            "write_ms": wrote.as_secs_f64() * 1e3, "read_ms": read[2], "find_us_median": finds[150], "find_us_p10": finds[30], "find_us_p90": finds[270]}));
        // Each event: a file for each table that it changes, with rows at -1 and +1.
        let bytes = fs::read(format!("{dir}/events.bin"))?;
        let mut b = bytes.as_slice();
        let (mut events, mut packed, mut whole, mut bare, mut made) = (0, 0, 0, 0, 0);
        let (mut median, mut packs) = (vec![], vec![]);
        let start = Instant::now();
        while !b.is_empty() {
            let n = number(&mut b);
            let was = number(&mut b);
            packed += was;
            packs.push(was);
            let mut changed = BTreeMap::<u8, Rows>::new();
            for _ in 0..n {
                let head = take(&mut b, 3);
                for (bit, weight) in [(1, -1), (2, 1)] {
                    if head[2] & bit != 0 {
                        let mut row = vals(&mut b, head[1] as usize)?;
                        row.push(Val::Int(weight));
                        changed.entry(head[0]).or_default().push(row);
                    }
                }
            }
            events += 1;
            // Every seventh is enough: a file takes a while to make.
            let sampled = events % 7 == 0;
            if !sampled {
                packed -= was;
                packs.pop();
                continue;
            }
            let mut sum = 0;
            for (t, rows) in &changed {
                let mut names = names(*t);
                names.push("weight".into());
                let array = table(&names, rows)?;
                let mut out = ByteBufferMut::empty();
                options().write(&mut out, array.to_array_stream()).await?;
                sum += out.len();
                let mut out = ByteBufferMut::empty();
                options().with_file_statistics(vec![]).exclude_dtype().write(&mut out, array.to_array_stream()).await?;
                bare += out.len();
                made += 1;
            }
            whole += sum;
            median.push(sum);
        }
        median.sort();
        packs.sort();
        println!("{}", json!({"what": "events", "compact": compact, "events": median.len(), "files": made, "packed": packed,
            "packed_median": packs[packs.len() / 2], "vortex": whole, "vortex_median": median[median.len() / 2],
            "vortex_without_schema": bare, "ms_each": start.elapsed().as_secs_f64() * 1e3 / median.len() as f64}));
    }
    let _ = Arc::new(());
    Ok(())
}
