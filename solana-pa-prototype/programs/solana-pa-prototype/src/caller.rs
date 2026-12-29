//! The caller check of a forwarder. EVM forwarders compare `msg.sender` with
//! the adapter's address; Solana has no `msg.sender`. Shared with the
//! forwarders built against this crate (anoma/anomapay-spl-token-forwarder).

use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::{get_stack_height, TRANSACTION_LEVEL_STACK_HEIGHT};
use solana_instructions_sysvar::{load_current_index_checked, load_instruction_at_checked};

/// Whether `program_id`, run as a transaction-level instruction, invoked the
/// running program itself: the analogue of `msg.sender == program_id`. False
/// also for an `ix_sysvar` that is not the instructions sysvar.
///
/// The sysvar holds only transaction-level instructions, so it names the
/// program this call descends from. That program is the immediate caller only
/// one level below it; deeper, another program invoked us.
pub fn is_called_by(program_id: &Pubkey, ix_sysvar: &AccountInfo) -> bool {
    get_stack_height() == TRANSACTION_LEVEL_STACK_HEIGHT + 1
        && load_current_index_checked(ix_sysvar)
            .and_then(|index| load_instruction_at_checked(index.into(), ix_sysvar))
            .is_ok_and(|instruction| instruction.program_id == *program_id)
}
