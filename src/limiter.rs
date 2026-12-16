use crate::error::{ApiError, Result};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

pub const MAX_BODY: usize = 1_048_576;
pub const LARGE_BODY: usize = 786_432;
pub const MAX_TRANSLATE: usize = 262_144;
thread_local! {
    static ACTIVE: Cell<usize> = const { Cell::new(0) };
    static TOTAL: Cell<usize> = const { Cell::new(0) };
    static RATES: RefCell<HashMap<String, (u64, u32)>> = RefCell::new(HashMap::new());
}

pub struct BodyPermit(bool);
impl BodyPermit {
    pub fn acquire(large: bool) -> Result<Self> {
        if TOTAL.with(|a| a.get() >= 4) {
            return Err(ApiError::new(
                429,
                "Request capacity exhausted; retry later",
            ));
        }
        if large
            && !ACTIVE.with(|a| {
                if a.get() >= 1 {
                    false
                } else {
                    a.set(a.get() + 1);
                    true
                }
            })
        {
            return Err(ApiError::new(
                429,
                "Large request capacity exhausted; retry later",
            ));
        }
        TOTAL.with(|a| a.set(a.get() + 1));
        Ok(Self(large))
    }
    pub fn grow(&mut self) -> Result<()> {
        if !self.0 {
            if ACTIVE.with(|a| a.get() >= 1) {
                return Err(ApiError::new(
                    429,
                    "Large request capacity exhausted; retry later",
                ));
            }
            ACTIVE.with(|a| a.set(a.get() + 1));
            self.0 = true;
        }
        Ok(())
    }
}
impl Drop for BodyPermit {
    fn drop(&mut self) {
        TOTAL.with(|a| a.set(a.get().saturating_sub(1)));
        if self.0 {
            ACTIVE.with(|a| a.set(a.get().saturating_sub(1)));
        }
    }
}

pub fn rate(id: &str, limit: u32, now: u64) -> Result<()> {
    RATES.with(|r| {
        let mut r = r.borrow_mut();
        let minute = now / 60_000;
        if r.len() >= 1024 {
            r.retain(|_, (m, _)| *m == minute);
        }
        if r.len() >= 1024 && !r.contains_key(id) {
            return Err(ApiError::new(429, "Rate limiter capacity exhausted"));
        }
        let entry = r.entry(id.into()).or_insert((minute, 0));
        if entry.0 != minute {
            *entry = (minute, 0);
        }
        if entry.1 >= limit {
            return Err(ApiError::new(429, "Rate limit exceeded"));
        }
        entry.1 += 1;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permit_lifetime_and_rate() {
        let p = BodyPermit::acquire(true).unwrap();
        assert!(BodyPermit::acquire(true).is_err());
        drop(p);
        assert!(BodyPermit::acquire(true).is_ok());
        assert!(rate("test", 1, 0).is_ok());
        assert!(rate("test", 1, 0).is_err());
        assert!(rate("test", 1, 60_000).is_ok());
        let mut permits = (0..4)
            .map(|_| BodyPermit::acquire(false).unwrap())
            .collect::<Vec<_>>();
        assert!(BodyPermit::acquire(false).is_err());
        permits[0].grow().unwrap();
        assert!(permits[1].grow().is_err());
        drop(permits);
        assert!(BodyPermit::acquire(true).is_ok());
    }
}
