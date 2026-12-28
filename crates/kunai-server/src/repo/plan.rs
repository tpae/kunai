//! What a plan allows a pin.

use super::*;

// ------------------------------------------------------------------ plans

/// The plan that applies to a pin: its account's, if it is linked to one,
/// else the instance default.
pub struct PlanOf {
    pub name: String,
    pub plan: Plan,
    pub account: Option<String>,
}

pub fn plan_of(s: &AppState, pin: &str) -> ApiResult<PlanOf> {
    let account = s.db.claim_of(pin)?;
    let (name, plan) = plan_of_account(s, account.as_deref())?;
    Ok(PlanOf { name, plan, account })
}

pub fn plan_of_account(s: &AppState, account: Option<&str>) -> ApiResult<(String, Plan)> {
    let assigned = match account {
        Some(a) => s.db.account_plan(a)?,
        None => None,
    };
    Ok(s.plans.resolve(assigned.as_deref()))
}

/// What a publish would add, for the plan check.
#[derive(Default, Debug)]
pub struct Adds {
    /// The largest file of the version.
    pub largest: u64,
    pub files: u64,
    /// Bytes of the version as a snapshot.
    pub version_bytes: u64,
    /// Bytes of blocks new to the pin.
    pub live: u64,
}

pub fn over(limit: &str, plan: &str, msg: String, allowed: u64, value: u64) -> ApiError {
    let mut e = ApiError::new(StatusCode::FORBIDDEN, "plan_limit", msg);
    e.extra = Some(json!({ "limit": limit, "plan": plan, "allowed": allowed, "value": value }));
    e
}

/// Refuse more versions or names than the pin's plan allows. A pin over its
/// limit may still move and delete names.
pub fn enforce_counts(s: &AppState, pin: &str, versions: u64, had: u64, names: u64) -> ApiResult<()> {
    let p = plan_of(s, pin)?;
    let n = &p.name;
    if let Some(max) = p.plan.names_per_pin
        && names > max
        && names > had
    {
        return Err(over(
            "names_per_pin",
            n,
            format!("this pin would have {names} branches and tags; the {n} plan allows {max}. Delete some it no longer needs"),
            max,
            names,
        ));
    }
    let all = s.db.version_count(pin)? + versions;
    if let Some(max) = p.plan.versions_per_pin
        && all > max
        && versions > 0
    {
        let msg = format!("this pin would have {all} versions; the {n} plan allows {max}. `kunai prune` removes those that no branch or tag leads to");
        return Err(over("versions_per_pin", n, msg, max, all));
    }
    Ok(())
}

pub(super) const READ_ONLY: &str = "The pin is read-only for new versions until it is under the limit; reading, unpinning and unsharing still work. \
                         Unpin versions it no longer needs, or ask the operator for a larger plan.";

/// Refuse a publish that would take the pin over a limit of its plan. A
/// pin already over a limit (after a downgrade, say) is read-only: every
/// publish is refused until unpins bring it under (D84).
pub fn enforce(s: &AppState, pin: &str, a: &Adds) -> ApiResult<()> {
    let p = plan_of(s, pin)?;
    let (n, l) = (&p.name, &p.plan);
    if let Some(max) = l.file_size
        && a.largest > max
    {
        return Err(over("file_size", n, format!("a file of {} is over the {n} plan's file size limit of {}", human(a.largest), human(max)), max, a.largest));
    }
    if let Some(max) = l.files_per_version
        && a.files > max
    {
        return Err(over("files_per_version", n, format!("this version has {} files; the {n} plan allows {max} files per version", a.files), max, a.files));
    }
    if let Some(max) = l.bytes_per_version
        && a.version_bytes > max
    {
        return Err(over(
            "bytes_per_version",
            n,
            format!("this version holds {}; the {n} plan allows {} per version", human(a.version_bytes), human(max)),
            max,
            a.version_bytes,
        ));
    }
    let (_, used) = s.db.usage(pin)?;
    if let Some(max) = l.live_bytes_per_pin
        && used + a.live > max
    {
        return Err(over(
            "live_bytes_per_pin",
            n,
            format!("this pin stores {} and this version adds {}; the {n} plan allows {} per pin. {READ_ONLY}", human(used), human(a.live), human(max)),
            max,
            used + a.live,
        ));
    }
    if let (Some(max), Some(acct)) = (l.live_bytes_per_account, &p.account) {
        let (_, used) = s.db.account_usage(acct)?;
        if used + a.live > max {
            return Err(over(
                "live_bytes_per_account",
                n,
                format!(
                    "the pins of this account store {} and this version adds {}; the {n} plan allows {} per account. {READ_ONLY}",
                    human(used),
                    human(a.live),
                    human(max)
                ),
                max,
                used + a.live,
            ));
        }
    }
    Ok(())
}

/// Refuse a change of a pin's plan without a publish (a claim or an
/// unclaim) that would leave the pin, or the account it would join, over
/// a limit of the plan it moves to. `intro` says what the change is and
/// `tail` what to do instead. The pin is measured as it stands: the
/// largest file, files and bytes of its biggest live version, and the
/// bytes it stores; an account's total leaves this pin out, so a claim
/// into the account it is already linked to never counts it twice.
pub(super) fn check_move(s: &AppState, pin: &str, n: &str, l: &Plan, account: Option<&str>, intro: &str, tail: &str) -> ApiResult<()> {
    let (largest, files, version_bytes) = s.db.version_maxima(pin)?;
    let (_, used) = s.db.usage(pin)?;
    let refuse = |limit: &str, what: String, allowed: u64, value: u64| {
        over(limit, n, format!("{intro}, over that plan's {limit} limit: {what}. {tail}"), allowed, value)
    };
    if let Some(max) = l.file_size.filter(|m| largest > *m) {
        return Err(refuse("file_size", format!("it holds a file of {} and the plan allows {} per file", human(largest), human(max)), max, largest));
    }
    if let Some(max) = l.files_per_version.filter(|m| files > *m) {
        return Err(refuse("files_per_version", format!("a version of it has {files} files and the plan allows {max} per version"), max, files));
    }
    if let Some(max) = l.bytes_per_version.filter(|m| version_bytes > *m) {
        return Err(refuse(
            "bytes_per_version",
            format!("a version of it holds {} and the plan allows {} per version", human(version_bytes), human(max)),
            max,
            version_bytes,
        ));
    }
    if let Some(max) = l.live_bytes_per_pin.filter(|m| used > *m) {
        return Err(refuse("live_bytes_per_pin", format!("it stores {} and the plan allows {} per pin", human(used), human(max)), max, used));
    }
    if let (Some(max), Some(acct)) = (l.live_bytes_per_account, account) {
        let (_, others) = s.db.account_usage_except(acct, pin)?;
        if used > 0 && others + used > max {
            return Err(refuse(
                "live_bytes_per_account",
                format!("the account's other pins store {} and this pin adds {}; the plan allows {} per account", human(others), human(used), human(max)),
                max,
                others + used,
            ));
        }
    }
    Ok(())
}
