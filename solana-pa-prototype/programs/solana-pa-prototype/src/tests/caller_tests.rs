//! `is_called_by` against a constructed instructions sysvar, at the stack
//! heights a stub reports.

use std::cell::Cell;

use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::TRANSACTION_LEVEL_STACK_HEIGHT;
use anchor_lang::solana_program::sysvar::instructions::{
    construct_instructions_data, BorrowedInstruction,
};
use solana_instructions_sysvar::ID as IX_SYSVAR_ID;
use solana_sysvar::program_stubs::{set_syscall_stubs, SyscallStubs};

use crate::caller::is_called_by;

const ADAPTER: Pubkey = Pubkey::new_from_array([1; 32]);
const OTHER: Pubkey = Pubkey::new_from_array([2; 32]);

thread_local! {
    static HEIGHT: Cell<u64> = const { Cell::new(0) };
}

struct Height;

impl SyscallStubs for Height {
    fn sol_get_stack_height(&self) -> u64 {
        HEIGHT.get()
    }
}

/// Whether the check accepts `ADAPTER` as the caller, in a transaction of
/// `programs` that runs its instruction `current`, `depth` calls below it.
fn accepts(programs: &[Pubkey], current: u16, depth: usize, sysvar: Pubkey) -> bool {
    set_syscall_stubs(Box::new(Height));
    HEIGHT.set((TRANSACTION_LEVEL_STACK_HEIGHT + depth) as u64);
    let instructions: Vec<_> = programs
        .iter()
        .map(|program_id| BorrowedInstruction {
            program_id,
            accounts: vec![],
            data: &[],
        })
        .collect();
    let mut data = construct_instructions_data(&instructions);
    // The runtime keeps the current instruction's index in the last two bytes.
    let index = data.len() - 2;
    data[index..].copy_from_slice(&current.to_le_bytes());
    let (mut lamports, owner) = (0, Pubkey::default());
    let ix_sysvar = AccountInfo::new(
        &sysvar,
        false,
        false,
        &mut lamports,
        &mut data,
        &owner,
        false,
    );
    is_called_by(&ADAPTER, &ix_sysvar)
}

#[test]
fn accepts_the_program_that_invoked_it() {
    assert!(accepts(&[OTHER, ADAPTER], 1, 1, IX_SYSVAR_ID));
}

#[test]
fn refuses_another_program() {
    assert!(!accepts(&[OTHER, ADAPTER], 0, 1, IX_SYSVAR_ID));
}

#[test]
fn refuses_a_transaction_level_call_and_a_relayed_one() {
    for depth in [0, 2] {
        assert!(!accepts(&[ADAPTER], 0, depth, IX_SYSVAR_ID));
    }
}

#[test]
fn refuses_an_account_that_is_not_the_sysvar() {
    assert!(!accepts(&[ADAPTER], 0, 1, OTHER));
}
