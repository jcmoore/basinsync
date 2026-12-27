//! Branches of Flows: new ones that go on from a point in another's history.
use crate::{flow_orders, lexidecimal::Viewpoint};
use anyhow::Result;
use num_bigint::BigUint;
use s3::Bucket;
use uuid::Uuid;

/// Where a branch came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub source: String,
    /// Of the source's marker that it goes on from, or zero without one.
    pub viewpoint: Viewpoint,
    /// Of the last of the source's events that it includes.
    pub milestone: BigUint,
    /// Whether that is kept for it.
    pub locked: bool,
}

/// A request to make a branch.
#[derive(Clone, Debug)]
pub struct Command {
    pub destination: String,
    pub source: String,
    /// `None` for the latest there is.
    pub milestone: Option<BigUint>,
    /// That Milestone if a BulkOrder has its event, or of the last event that any has.
    pub found: Option<BigUint>,
    pub at: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Exists,
    NoSource,
    Compacted,
    NoMilestone,
}

pub struct Lock {
    pub destination: String,
    pub viewpoint: Viewpoint,
    pub milestone: BigUint,
    pub created: String,
}
#[derive(Debug)]
pub struct Page<T> {
    pub found: Vec<T>,
    /// What to go on after, if there is more.
    pub next: Option<String>,
}
impl<T> Default for Page<T> {
    fn default() -> Self {
        Self {
            found: vec![],
            next: None,
        }
    }
}

/// What a request to branch at `milestone` finds in the source's Analogue: that one if some
/// BulkOrder has it, or without any, the last that the latest BulkOrder has.
pub async fn find(
    bucket: &Bucket,
    (source, revision): (&str, &Uuid),
    milestone: Option<&BigUint>,
) -> Result<Option<BigUint>> {
    let Some(last) = flow_orders::last_order(bucket, source, revision, milestone).await? else {
        return Ok(None);
    };
    Ok(match milestone {
        Some(milestone) => last.order.covers(milestone).then(|| milestone.clone()),
        None => Some(last.order.highest - 1u8),
    })
}
