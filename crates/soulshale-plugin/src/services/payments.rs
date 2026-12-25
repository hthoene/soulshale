//! Payments with a number (`soulshale.services` 1.4): made at most once, and still known after a
//! crash.

use std::ffi::c_void;
use std::sync::Arc;

use soulshale_abi::services::{
    EconomyPayment, EconomyPaymentsSpec, EconomyResult, economy_change, payment_state,
};
use soulshale_abi::{self as abi, Status, Uuid, status};

use super::{
    Economy, EconomyProvider, Outcome, ServicePriority, drop_box, register_economy,
    unregister_economy,
};
use crate::entry::guard;
use crate::error::{ErrorCode, Result};
use crate::raw;
use crate::text::str;

/// What became of a payment with a number ([`Economy::payment`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentState {
    /// Made and on disk, together with the balances: it is still made after a kill.
    Saved,
    /// Made, but not on disk yet: after a kill it may never have been. Keep your own note until
    /// it is [`PaymentState::Saved`].
    Pending,
    /// Not made, for certain: it can be made with this number.
    No,
    /// Nobody can say: no economy, one without numbers, or one that cannot read its data. The
    /// payment may be made or not, so do not repeat it.
    Unknown,
}

impl PaymentState {
    fn from_raw(state: u32) -> PaymentState {
        match state {
            payment_state::SAVED => PaymentState::Saved,
            payment_state::PENDING => PaymentState::Pending,
            payment_state::NO => PaymentState::No,
            _ => PaymentState::Unknown,
        }
    }

    fn raw(self) -> u32 {
        match self {
            PaymentState::Saved => payment_state::SAVED,
            PaymentState::Pending => payment_state::PENDING,
            PaymentState::No => payment_state::NO,
            PaymentState::Unknown => payment_state::UNKNOWN,
        }
    }
}

/// Payments with a number, which are made at most once. `id` is any UUID the plugin chose for this
/// one payment, such as a random one; it counts for the whole server. Write it down before the
/// payment, and ask [`Economy::payment`] after a crash.
///
/// The same number again changes nothing and is refused with
/// [`Refusal::AlreadyDone`](super::Refusal::AlreadyDone). A refused payment leaves its number free,
/// so it can be tried again. The errors:
///
/// - [`ErrorCode::Unsupported`]: the economy (or this server) has no payments with a number, or not
///   of this kind. Nothing was paid; it is never paid without the number instead.
/// - [`ErrorCode::InvalidArgument`]: a payment with this number is made and has another kind,
///   account, currency or amount. Nothing was paid.
/// - [`ErrorCode::NotFound`], [`ErrorCode::Busy`], [`ErrorCode::Disabled`]: nothing was paid.
/// - Any other: the economy failed, so ask [`Economy::payment`].
impl Economy {
    /// [`Economy::deposit`] with a number.
    pub fn deposit_once(id: Uuid, account: Uuid, currency: &str, amount: f64) -> Result<Outcome> {
        Economy::change_once(
            id,
            economy_change::DEPOSIT,
            account,
            account,
            currency,
            amount,
        )
    }

    /// [`Economy::withdraw`] with a number.
    pub fn withdraw_once(id: Uuid, account: Uuid, currency: &str, amount: f64) -> Result<Outcome> {
        Economy::change_once(
            id,
            economy_change::WITHDRAW,
            account,
            account,
            currency,
            amount,
        )
    }

    /// [`Economy::transfer`] with a number, always in one step: an economy that cannot do that
    /// answers [`ErrorCode::Unsupported`].
    pub fn transfer_once(
        id: Uuid,
        from: Uuid,
        to: Uuid,
        currency: &str,
        amount: f64,
    ) -> Result<Outcome> {
        Economy::change_once(id, economy_change::TRANSFER, from, to, currency, amount)
    }

    /// What became of the payment with the number `id`. Economies keep numbers for at least 30
    /// days: do not ask for older ones. The only error to expect is [`ErrorCode::Busy`] inside
    /// [`calls::no_wait`](crate::calls::no_wait).
    ///
    /// Only the economy of the highest priority is asked. After a change of the economy plugin the
    /// new one says [`PaymentState::No`] to payments of the old one, so note the plugin
    /// ([`providers`](super::providers) names it) with the number, and take the answer of another
    /// one as [`PaymentState::Unknown`].
    pub fn payment(id: Uuid) -> Result<PaymentState> {
        match raw::services::economy_payment(id) {
            Ok(state) => Ok(PaymentState::from_raw(state)),
            // A server without `soulshale.services` 1.4.
            Err(e) if e.code() == ErrorCode::Unsupported => Ok(PaymentState::Unknown),
            Err(e) => Err(e),
        }
    }

    fn change_once(
        id: Uuid,
        kind: u32,
        account: Uuid,
        other: Uuid,
        currency: &str,
        amount: f64,
    ) -> Result<Outcome> {
        raw::services::economy_change_once(id, kind, account, other, currency, amount)
            .map(|r| Outcome::from_raw(&r))
    }
}

/// What a payment moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaymentKind {
    /// Adds the amount to this account.
    Deposit(Uuid),
    /// Takes the amount from this account.
    Withdraw(Uuid),
    /// Moves the amount between two accounts.
    Transfer {
        /// The account that pays.
        from: Uuid,
        /// The account that gets it.
        to: Uuid,
    },
}

/// A payment with a number, as a [`NumberedEconomyProvider`] gets it. Keep all of it with the
/// number: a payment that is not equal is another one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberedPayment<'a> {
    /// What it moves.
    pub kind: PaymentKind,
    /// The currency; empty: the default.
    pub currency: &'a str,
    /// The amount: finite, not negative.
    pub amount: f64,
}

/// An economy that also takes payments with a number. It keeps the numbers itself, and promises:
///
/// - **A payment is made once.** Finding the number, changing the balances and noting the number
///   happen under one lock, as two threads may come with the same number.
/// - **The number is saved in the same write as the balances,** so that after a kill both are there
///   or neither is.
/// - **The whole payment is kept with the number,** for at least 30 days.
/// - **A refused payment keeps no number.**
pub trait NumberedEconomyProvider: EconomyProvider {
    /// Makes the payment `id`. If it is made already, nothing changes: the answer is refused with
    /// [`Refusal::AlreadyDone`](super::Refusal::AlreadyDone) when the payment is the same, and an
    /// error with [`ErrorCode::InvalidArgument`] when it is not.
    ///
    /// A transfer is one step: when the deposit cannot be made, nothing was withdrawn. An error
    /// with [`ErrorCode::Unsupported`], before anything changed, for a kind the economy cannot make
    /// this way.
    fn pay(&self, id: Uuid, payment: &NumberedPayment<'_>) -> Result<Outcome>;
    /// What became of the payment `id`. [`PaymentState::Saved`] only once it is on disk (after an
    /// `fsync`, or a commit of the database that waits for one). [`PaymentState::No`] only for
    /// certain: [`PaymentState::Unknown`] while the numbers are not loaded or cannot be read.
    fn payment(&self, id: Uuid) -> PaymentState;
}

type NumberedBox = Arc<dyn NumberedEconomyProvider>;

/// The side of a [`NumberedEconomyProvider`] without numbers.
struct Plain(NumberedBox);

impl EconomyProvider for Plain {
    fn name(&self) -> String {
        self.0.name()
    }

    fn fractional_digits(&self) -> i32 {
        self.0.fractional_digits()
    }

    fn currency_name(&self, currency: &str, plural: bool) -> String {
        self.0.currency_name(currency, plural)
    }

    fn format(&self, currency: &str, amount: f64) -> String {
        self.0.format(currency, amount)
    }

    fn has_account(&self, account: Uuid) -> bool {
        self.0.has_account(account)
    }

    fn create_account(&self, account: Uuid) -> Result<()> {
        self.0.create_account(account)
    }

    fn balance(&self, account: Uuid, currency: &str) -> Result<f64> {
        self.0.balance(account, currency)
    }

    fn deposit(&self, account: Uuid, currency: &str, amount: f64) -> Result<Outcome> {
        self.0.deposit(account, currency, amount)
    }

    fn withdraw(&self, account: Uuid, currency: &str, amount: f64) -> Result<Outcome> {
        self.0.withdraw(account, currency, amount)
    }

    fn transfer(
        &self,
        from: Uuid,
        to: Uuid,
        currency: &str,
        amount: f64,
    ) -> Option<Result<Outcome>> {
        self.0.transfer(from, to, currency, amount)
    }
}

/// Becomes an economy provider that takes payments with a number; replaces this plugin's earlier
/// one. [`unregister_economy`] removes it. An error with [`ErrorCode::Unsupported`] on a server
/// without `soulshale.services` 1.4: there [`register_economy`] still works.
pub fn register_numbered_economy(
    priority: ServicePriority,
    provider: impl NumberedEconomyProvider,
) -> Result<()> {
    let provider: NumberedBox = Arc::new(provider);
    register_economy(priority, Plain(Arc::clone(&provider)))?;
    let user: *mut NumberedBox = Box::into_raw(Box::new(provider));
    let spec = EconomyPaymentsSpec {
        size: abi::size_of::<EconomyPaymentsSpec>(),
        user: user.cast(),
        drop: Some(drop_box::<NumberedBox>),
        pay,
        state,
    };
    // SAFETY: `user` is the box the functions and `drop` expect, and it stays until the host drops
    // it.
    let result = unsafe { raw::services::economy_payments_register(&spec) };
    if result.is_err() {
        // SAFETY: refused: the host never frees it, so it is still this call's.
        drop(unsafe { Box::from_raw(user) });
        let _ = unregister_economy();
    }
    result
}

unsafe extern "C" fn pay(
    user: *mut c_void,
    payment: *const EconomyPayment,
    result: *mut EconomyResult,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the provider; the arguments are valid for the call.
        let (provider, payment, result) = unsafe {
            (
                &**user.cast::<NumberedBox>(),
                payment.as_ref(),
                result.as_mut(),
            )
        };
        let (Some(p), Some(result)) = (payment, result) else {
            return status::INVALID_ARGUMENT;
        };
        let kind = match p.kind {
            economy_change::DEPOSIT => PaymentKind::Deposit(p.account),
            economy_change::WITHDRAW => PaymentKind::Withdraw(p.account),
            economy_change::TRANSFER => PaymentKind::Transfer {
                from: p.account,
                to: p.other,
            },
            _ => return status::UNSUPPORTED,
        };
        let payment = NumberedPayment {
            kind,
            // SAFETY: the host's string is valid for the call.
            currency: unsafe { str(p.currency) },
            amount: p.amount,
        };
        match provider.pay(p.id, &payment) {
            Ok(outcome) => {
                *result = outcome.to_raw();
                status::OK
            }
            Err(e) => e.status(),
        }
    })
}

unsafe extern "C" fn state(user: *mut c_void, id: Uuid, out: *mut u32) -> Status {
    guard(|| {
        // SAFETY: `user` is the provider; the host's output is valid for the call.
        let (provider, out) = unsafe { (&**user.cast::<NumberedBox>(), out.as_mut()) };
        let Some(out) = out else {
            return status::INVALID_ARGUMENT;
        };
        *out = provider.payment(id).raw();
        status::OK
    })
}

#[cfg(test)]
mod tests;
