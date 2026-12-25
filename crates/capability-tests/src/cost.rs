//! What capability tests may cost (docs/spec/capability-tests.md#costo): the ceiling the
//! control plane shows before a launch, the confirmation it asks for, and the cap the node
//! applies before each request. All in integers: [`Amount`] is 10^-10 currency units, and
//! the worst case of a request is computed exactly in 10^-16 units (price per million
//! tokens times tokens), so that rounding happens once, up, at the end.

use lgw_config::Price;
use lgw_config::money::{self, Amount};
use serde::{Deserialize, Serialize};

use crate::{Probe, ProbeName, ProbeRequest, Suite};

/// Units of 10^-16 in one [`Amount`] unit: a price per million tokens times one token.
const PER_MTOK: i128 = 1_000_000;

/// The prices an estimate needs. A missing one is zero, as in the metering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnitPrice {
    pub input_per_mtok: Amount,
    pub output_per_mtok: Amount,
    pub per_request: Amount,
}

impl UnitPrice {
    /// From decimal strings as the Admin API and the snapshot write them; `None` when one
    /// of them is not a valid amount.
    pub fn parse(
        input_per_mtok: Option<&str>,
        output_per_mtok: Option<&str>,
        per_request: Option<&str>,
    ) -> Option<UnitPrice> {
        let p = |v: Option<&str>| v.map_or(Some(0), money::parse);
        Some(UnitPrice {
            input_per_mtok: p(input_per_mtok)?,
            output_per_mtok: p(output_per_mtok)?,
            per_request: p(per_request)?,
        })
    }

    /// The price of a deployment in the snapshot; `None` when an amount does not parse,
    /// which the control plane never compiles.
    pub fn of(price: &Price) -> Option<UnitPrice> {
        UnitPrice::parse(
            price.input_per_mtok.as_deref(),
            price.output_per_mtok.as_deref(),
            price.per_request.as_deref(),
        )
    }

    /// The worst case of one request, in 10^-16 units: every estimated input token and
    /// the whole output limit.
    fn ceiling(&self, request: &ProbeRequest) -> i128 {
        i128::from(request.input_tokens_estimate) * self.input_per_mtok
            + i128::from(request.max_output_tokens()) * self.output_per_mtok
            + self.per_request * PER_MTOK
    }
}

/// The cost ceiling of these probes, rounded up to ten decimals; `None` without a price.
pub fn estimate(probes: &[ProbeName], price: Option<&UnitPrice>) -> Option<Amount> {
    let price = price?;
    let suite = Suite::get();
    let total: i128 = probes
        .iter()
        .flat_map(|name| &suite.probe(*name).requests)
        .map(|r| price.ceiling(r))
        .sum();
    Some(total.div_euclid(PER_MTOK) + i128::from(total.rem_euclid(PER_MTOK) != 0))
}

/// The worst case of request `index` of `probe`, rounded up to ten decimals: what the cap
/// counts for a call whose usage the node does not know (cut by the deadline or a timeout,
/// a stream that ended without its usage). Zero for an index the probe does not have.
pub fn ceiling(probe: &Probe, index: usize, price: &UnitPrice) -> Amount {
    let exact = probe.requests.get(index).map_or(0, |r| price.ceiling(r));
    exact.div_euclid(PER_MTOK) + i128::from(exact.rem_euclid(PER_MTOK) != 0)
}

/// What the admin confirms to launch a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confirmation {
    /// A local deployment: nothing to pay.
    None,
    /// A spending limit, at least the estimate.
    MaxCost,
    /// No price to estimate with: the admin accepts a cost nobody can tell in advance.
    AcceptUnknownCost,
}

pub fn confirmation(local: bool, amount: Option<Amount>) -> Confirmation {
    match (local, amount) {
        (true, _) => Confirmation::None,
        (false, Some(_)) => Confirmation::MaxCost,
        (false, None) => Confirmation::AcceptUnknownCost,
    }
}

/// The cap of a test with `max_cost`: whether what was spent so far plus the worst case of
/// request `index` of `probe` stays within it. Without a price the node cannot tell, and
/// the request is not sent (it fails closed, with `cost_cap`).
pub fn allowed(
    probe: &Probe,
    index: usize,
    price: Option<&UnitPrice>,
    spent: Amount,
    max_cost: Amount,
) -> bool {
    match (price, probe.requests.get(index)) {
        (Some(price), Some(request)) => {
            spent * PER_MTOK + price.ceiling(request) <= max_cost * PER_MTOK
        }
        _ => false,
    }
}
