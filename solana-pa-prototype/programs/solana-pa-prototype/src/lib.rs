use anchor_lang::prelude::*;

// The address comes from env/<cluster>.env, which the build scripts export.
declare_id!(Pubkey::from_str_const(env!("PROTOCOL_ADAPTER_PROGRAM_ID")));

// CPI client and types of the RISC Zero verifier router, generated from
// idls/verifier_router.json: the IDL of risc0/risc0-solana v3.0.0 (ee415935),
// the release the deployed verifiers run, built from that source with its
// Anchor 0.31.1 (the IDL committed in that repository is stale). The
// real-mode suite exercises it against the deployed router.
declare_program!(verifier_router);

/// The RISC Zero verifier router this build verifies through: pa-evm's
/// immutable `RISC_ZERO_VERIFIER_ROUTER`, which each implementation takes at
/// construction, so an upgrade can change it. From env/<cluster>.env, as the
/// program's own address.
pub const RISC_ZERO_VERIFIER_ROUTER: Pubkey =
    Pubkey::from_str_const(env!("RISC_ZERO_VERIFIER_ROUTER"));

/// The selector of the RISC Zero verifier this build accepts proofs for:
/// pa-evm's immutable `RISC_ZERO_VERIFIER_SELECTOR`. From env/<cluster>.env.
pub const RISC_ZERO_VERIFIER_SELECTOR: [u8; 4] =
    groth16::selector_from_hex(env!("RISC_ZERO_VERIFIER_SELECTOR"));

// pa-evm's constructor refuses a zero router or selector; a build does here.
const _: () = assert!(
    !groth16::is_zero(RISC_ZERO_VERIFIER_ROUTER.as_array()),
    "ZeroRiscZeroVerifierRouterNotAllowed: RISC_ZERO_VERIFIER_ROUTER is the zero key"
);
const _: () = assert!(
    !groth16::is_zero(&RISC_ZERO_VERIFIER_SELECTOR),
    "ZeroRiscZeroVerifierSelectorNotAllowed: RISC_ZERO_VERIFIER_SELECTOR is zero"
);

#[cfg(all(
    feature = "custom-heap",
    target_os = "solana",
    not(feature = "no-entrypoint")
))]
#[global_allocator]
static GLOBAL_ALLOCATOR: CustomHeapAllocator = CustomHeapAllocator;

#[cfg(all(
    feature = "custom-heap",
    target_os = "solana",
    not(feature = "no-entrypoint")
))]
struct CustomHeapAllocator;

#[cfg(all(
    feature = "custom-heap",
    target_os = "solana",
    not(feature = "no-entrypoint")
))]
unsafe impl std::alloc::GlobalAlloc for CustomHeapAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        const EXTENDED_HEAP_BYTES: usize = 256 * 1024;

        let heap_start = anchor_lang::solana_program::entrypoint::HEAP_START_ADDRESS as usize;
        let default_heap_end = heap_start + anchor_lang::solana_program::entrypoint::HEAP_LENGTH;
        let extended_heap_end = heap_start + EXTENDED_HEAP_BYTES;
        let state_end = heap_start + std::mem::size_of::<usize>();
        let pos_ptr = heap_start as *mut usize;

        let current_pos = *pos_ptr;
        let pos = if current_pos == 0 {
            default_heap_end
        } else {
            current_pos
        };

        let floor = if pos > default_heap_end {
            default_heap_end
        } else {
            state_end
        };

        if let Some(next_pos) = allocate_from(pos, floor, layout) {
            *pos_ptr = next_pos;
            return next_pos as *mut u8;
        }

        if pos <= default_heap_end {
            if let Some(next_pos) = allocate_from(extended_heap_end, default_heap_end, layout) {
                *pos_ptr = next_pos;
                return next_pos as *mut u8;
            }
        }

        std::ptr::null_mut()
    }

    #[inline]
    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: std::alloc::Layout) {}
}

#[cfg(all(
    feature = "custom-heap",
    target_os = "solana",
    not(feature = "no-entrypoint")
))]
#[inline]
fn allocate_from(pos: usize, floor: usize, layout: std::alloc::Layout) -> Option<usize> {
    let next_pos = pos.checked_sub(layout.size())? & !(layout.align().wrapping_sub(1));
    (next_pos >= floor).then_some(next_pos)
}

pub mod error;
pub mod events;
pub mod external_calls;
pub mod groth16;
#[cfg(feature = "idl-build")]
pub mod idl_seeds;
pub mod marker;
pub mod merkle;
pub mod nullifier;
pub mod root;
pub mod settle;
pub mod state;
#[cfg(test)]
mod tests;
pub mod types;
mod u256;
pub mod upgrade;

use arm_core::aggregation_instance::AggregationResourceInstance;
use arm_core::transaction::{Delta, Transaction};
pub use error::PAError;
use events::event_discriminator;
use groth16::{check_selector, prepare_proof_for_verification};
use merkle::{required_depth_for_leaves, EMPTY_TREE_ROOT_INITIAL, MAX_TREE_DEPTH};
use state::*;
pub use u256::U256;

#[program]
pub mod protocol_adapter {
    use super::*;

    /// Initialize a new PAState account, owned by `initial_owner`.
    ///
    /// Signed by the program's upgrade authority, the deployer, who alone may
    /// initialize it; it hands that authority to the program's
    /// `UPGRADE_AUTHORITY_SEED` PDA, so from then on only `upgrade`, for the
    /// owner, upgrades the program. Takes no remaining accounts. The
    /// empty-tree root equals `PADDING_LEAF`, which `is_root_valid` accepts
    /// unconditionally, so transactions built against the initial tree stay
    /// valid without a genesis marker. Like pa-evm's initializer, it sets the
    /// owner, starts on the empty kind tree, and announces both;
    /// `set_kind_tree_root` installs any other kind tree.
    pub fn initialize<'info>(
        ctx: Context<'info, Initialize<'info>>,
        initial_owner: Pubkey,
    ) -> Result<()> {
        require!(
            initial_owner != Pubkey::default(),
            PAError::OwnableInvalidOwner
        );
        // pa-evm's initializer's sanity check: the verifier is not paused already.
        require!(
            !verifier_paused(&ctx.accounts.verifier_entry)?,
            PAError::RiscZeroVerifierPaused
        );
        let pa_state = ctx.accounts.pa_state.to_account_info();
        marker::create_or_adopt_pda(
            &crate::ID,
            &[PA_STATE_SEED, &[ctx.bumps.pa_state]],
            &ctx.accounts.payer.to_account_info(),
            &pa_state,
            &ctx.accounts.system_program.to_account_info(),
            PAStateAccount::INITIAL_SPACE,
            Rent::get()?.minimum_balance(PAStateAccount::INITIAL_SPACE),
        )?;
        PAStateAccount::running(ctx.bumps.pa_state, initial_owner)
            .try_serialize(&mut &mut pa_state.try_borrow_mut_data()?[..])?;
        upgrade::hand_upgrade_authority_to_program(
            &crate::ID,
            ctx.bumps.upgrade_authority,
            &ctx.accounts.program_data.to_account_info(),
            &ctx.accounts.payer.to_account_info(),
            &ctx.accounts.upgrade_authority.to_account_info(),
            &ctx.accounts.bpf_loader_upgradeable.to_account_info(),
        )?;

        // pa-evm's initializer sets the owner (OwnableUpgradeable's
        // `OwnershipTransferred` from the zero address), adds the empty
        // tree's root, then installs the empty kind tree.
        emit_cpi!(OwnershipTransferred {
            previous_owner: Pubkey::default(),
            new_owner: initial_owner,
        });
        emit_cpi!(CommitmentTreeRootAdded {
            root: EMPTY_TREE_ROOT_INITIAL.into(),
        });
        emit_cpi!(KindTreeRootUpdated {
            kind_tree_root: EMPTY_KIND_TREE_ROOT,
        });
        // OpenZeppelin's `initializer` announces the version once the body ran.
        emit_cpi!(Initialized {
            version: SCHEMA_VERSION.into(),
        });

        msg!("PAState initialized with empty commitment tree");
        Ok(())
    }

    /// Settle a transaction: verify proofs, update commitment tree, mark nullifiers.
    pub fn settle<'info>(
        ctx: Context<'info, Settle<'info>>,
        transaction_data: Vec<u8>,
    ) -> Result<()> {
        require!(!ctx.accounts.pa_state.paused, PAError::EnforcedPause);

        let tx: Transaction = bincode::deserialize(&transaction_data)
            .map_err(|_| error!(PAError::InvalidTransactionData))?;

        let pa_state_info = ctx.accounts.pa_state.to_account_info();
        let payer = ctx.accounts.payer.to_account_info();

        let events = events::EventCpi {
            authority: ctx.accounts.event_authority.to_account_info(),
        };

        execute_settlement(
            &mut ctx.accounts.pa_state,
            &tx,
            SettlementAccounts {
                pa_state: pa_state_info,
                payer,
                system_program: ctx.accounts.system_program.to_account_info(),
                new_root_marker: ctx.accounts.new_root_marker.as_deref(),
                remaining: ctx.remaining_accounts,
                verifier: VerifierAccounts {
                    router_program_id: ctx.accounts.verifier_router_program.key(),
                    router: ctx.accounts.router.to_account_info(),
                    verifier_entry: ctx.accounts.verifier_entry.to_account_info(),
                    verifier_program: ctx.accounts.verifier_program.to_account_info(),
                },
                events,
            },
        )?;
        msg!("Settlement complete");
        Ok(())
    }

    /// Initialize a TxData account for chunked upload.
    pub fn txdata_init(
        ctx: Context<TxDataInit>,
        upload_id: u64,
        capacity: u32,
        expires_slot: u64,
    ) -> Result<()> {
        let clock = Clock::get()?;
        validate_expiry_bounds(&ctx.accounts.pa_state, clock.slot, expires_slot)?;

        let txdata = &mut ctx.accounts.tx_data;
        txdata.bump = ctx.bumps.tx_data;
        txdata.authority = ctx.accounts.authority.key();
        txdata.refund = ctx.accounts.authority.key();
        txdata.written_len = 0;
        txdata.expires_slot = expires_slot;
        txdata.payload = vec![0u8; capacity as usize];

        msg!(
            "TxData initialized: upload_id={}, capacity={}, expires_slot={}",
            upload_id,
            capacity,
            expires_slot
        );
        Ok(())
    }

    /// Write a chunk to TxData.
    pub fn txdata_write(
        ctx: Context<TxDataWrite>,
        upload_id: u64,
        offset: u32,
        data: Vec<u8>,
    ) -> Result<()> {
        let txdata = &mut ctx.accounts.tx_data;

        let clock = Clock::get()?;
        require!(clock.slot <= txdata.expires_slot, PAError::TxDataExpired);

        txdata.write_chunk(offset, &data)?;

        msg!(
            "TxData write: upload_id={}, {} bytes at offset {}",
            upload_id,
            data.len(),
            offset
        );
        Ok(())
    }

    /// Close a TxData account and reclaim rent.
    pub fn txdata_close(_ctx: Context<TxDataClose>, upload_id: u64) -> Result<()> {
        msg!("TxData closed: upload_id={}", upload_id);
        Ok(())
    }

    /// Extend the expiration deadline of a TxData account.
    pub fn txdata_extend(
        ctx: Context<TxDataExtend>,
        upload_id: u64,
        new_expires_slot: u64,
    ) -> Result<()> {
        let clock = Clock::get()?;
        validate_expiry_bounds(&ctx.accounts.pa_state, clock.slot, new_expires_slot)?;

        let txdata = &mut ctx.accounts.tx_data;

        // New expiry must be strictly greater than current (prevent no-op or shortening)
        require!(
            new_expires_slot > txdata.expires_slot,
            PAError::TxDataExtendMustIncrease
        );

        let old_expires = txdata.expires_slot;
        txdata.expires_slot = new_expires_slot;

        msg!(
            "TxData extended: upload_id={}, old_expires={}, new_expires={}",
            upload_id,
            old_expires,
            new_expires_slot
        );
        Ok(())
    }

    /// Close an expired TxData account. Anyone can call; rent goes to `refund`.
    pub fn txdata_close_expired(
        ctx: Context<TxDataCloseExpired>,
        upload_id: u64,
        authority: Pubkey,
    ) -> Result<()> {
        let clock = Clock::get()?;
        let txdata = &ctx.accounts.tx_data;

        require!(clock.slot > txdata.expires_slot, PAError::TxDataNotExpired);

        msg!(
            "Expired TxData closed: upload_id={}, expires_slot={}, current_slot={}",
            upload_id,
            txdata.expires_slot,
            clock.slot
        );
        // `{}` on a Pubkey links base58 encoding into the program (about 11 KiB); the log syscall does not.
        authority.log();
        Ok(())
    }

    /// Update TxData expiry configuration (authority only).
    pub fn update_expiry_config(
        ctx: Context<UpdateExpiryConfig>,
        new_min_expiry_slots: u64,
        new_max_expiry_slots: u64,
    ) -> Result<()> {
        require!(
            new_min_expiry_slots < new_max_expiry_slots,
            PAError::InvalidExpiryConfig
        );
        require!(
            new_min_expiry_slots >= MIN_ALLOWED_EXPIRY,
            PAError::InvalidExpiryConfig
        );
        require!(
            new_max_expiry_slots <= SEVEN_DAYS_SLOTS,
            PAError::InvalidExpiryConfig
        );

        let state = &mut ctx.accounts.pa_state;
        let old_min = state.min_expiry_slots;
        let old_max = state.max_expiry_slots;

        state.min_expiry_slots = new_min_expiry_slots;
        state.max_expiry_slots = new_max_expiry_slots;

        msg!(
            "Expiry config updated: min {} -> {}, max {} -> {}",
            old_min,
            new_min_expiry_slots,
            old_max,
            new_max_expiry_slots
        );
        Ok(())
    }

    /// Execute settlement from a TxData account.
    pub fn settle_from_txdata<'info>(
        ctx: Context<'info, SettleFromTxData<'info>>,
        upload_id: u64,
    ) -> Result<()> {
        require!(!ctx.accounts.pa_state.paused, PAError::EnforcedPause);

        let txdata = &ctx.accounts.tx_data;

        let clock = Clock::get()?;
        require!(clock.slot <= txdata.expires_slot, PAError::TxDataExpired);

        let tx: Transaction = bincode::deserialize(&txdata.payload[..txdata.written_len as usize])
            .map_err(|_| error!(PAError::InvalidTransactionData))?;

        let pa_state_info = ctx.accounts.pa_state.to_account_info();
        let payer = ctx.accounts.authority.to_account_info();

        let events = events::EventCpi {
            authority: ctx.accounts.event_authority.to_account_info(),
        };

        execute_settlement(
            &mut ctx.accounts.pa_state,
            &tx,
            SettlementAccounts {
                pa_state: pa_state_info,
                payer,
                system_program: ctx.accounts.system_program.to_account_info(),
                new_root_marker: ctx.accounts.new_root_marker.as_deref(),
                remaining: ctx.remaining_accounts,
                verifier: VerifierAccounts {
                    router_program_id: ctx.accounts.verifier_router_program.key(),
                    router: ctx.accounts.router.to_account_info(),
                    verifier_entry: ctx.accounts.verifier_entry.to_account_info(),
                    verifier_program: ctx.accounts.verifier_program.to_account_info(),
                },
                events,
            },
        )?;

        msg!("Settlement from TxData complete: upload_id={}", upload_id);
        Ok(())
    }

    /// Pause settlement. Mirrors pa-evm's `pause()`: owner-only, refused
    /// while already paused (`EnforcedPause`), announced with `Paused`.
    /// While paused, `settle` and `settle_from_txdata` refuse every
    /// transaction; nothing else is gated.
    ///
    /// A permanent shutdown is a pause followed by `renounce_ownership`, as
    /// on pa-evm: with no owner, no one can unpause or upgrade.
    /// `close_markers_batch`, which requires a paused adapter, exists only in
    /// `dev-teardown` builds (never present in production) to reclaim a
    /// development deployment's marker rent.
    pub fn pause(ctx: Context<OwnerOnly>) -> Result<()> {
        let state = &mut ctx.accounts.pa_state;
        require!(!state.paused, PAError::EnforcedPause);
        state.paused = true;
        emit_cpi!(Paused {
            account: ctx.accounts.authority.key(),
        });
        Ok(())
    }

    /// Resume settlement. Mirrors pa-evm's `unpause()`: owner-only, refused
    /// while not paused (`ExpectedPause`), announced with `Unpaused`.
    pub fn unpause(ctx: Context<OwnerOnly>) -> Result<()> {
        let state = &mut ctx.accounts.pa_state;
        require!(state.paused, PAError::ExpectedPause);
        state.paused = false;
        emit_cpi!(Unpaused {
            account: ctx.accounts.authority.key(),
        });
        Ok(())
    }

    /// Whether the router has paused the verifier this deployment routes to.
    /// Mirrors pa-evm's `riscZeroVerifierPaused()`: read by simulation.
    pub fn risc_zero_verifier_paused(ctx: Context<VerifierPauseStatus>) -> Result<bool> {
        verifier_paused(&ctx.accounts.verifier_entry)
    }

    /// The verifier router this build verifies through. Mirrors pa-evm's
    /// `RISC_ZERO_VERIFIER_ROUTER()`: read by simulation.
    pub fn risc_zero_verifier_router(_ctx: Context<Version>) -> Result<Pubkey> {
        Ok(RISC_ZERO_VERIFIER_ROUTER)
    }

    /// The selector of the verifier this build accepts proofs for. Mirrors
    /// pa-evm's `RISC_ZERO_VERIFIER_SELECTOR()`: read by simulation.
    pub fn risc_zero_verifier_selector(_ctx: Context<Version>) -> Result<[u8; 4]> {
        Ok(RISC_ZERO_VERIFIER_SELECTOR)
    }

    /// Replace the stored kind tree root: from then on a transaction settles
    /// when proven against this kind tree or against the empty one. Mirrors
    /// pa-evm's `setKindTreeRoot`: authority only, zero rejected, the change
    /// emitted. A kind tree changes whenever a token or a circuit version is
    /// listed, and transactions proven against the previous kind tree are
    /// rejected from this point on.
    pub fn set_kind_tree_root(ctx: Context<OwnerOnly>, new_kind_tree_root: [u8; 32]) -> Result<()> {
        require!(
            new_kind_tree_root != [0u8; 32],
            PAError::ZeroKindTreeRootNotAllowed
        );
        ctx.accounts.pa_state.kind_tree_root = new_kind_tree_root;
        emit_cpi!(KindTreeRootUpdated {
            kind_tree_root: new_kind_tree_root,
        });
        Ok(())
    }

    /// Add logic refs to the denylists, each to the one for consumed
    /// resources (`consumed`) or to the one for created resources. Mirrors
    /// pa-evm's `denyLogicRefs`: owner-only, the zero ref and a ref already on
    /// its denylist are rejected, no entry is ever removed, and each addition
    /// emits `LogicRefDenied`. A ref on the created side only is
    /// deprecated: transactions still consume its resources. A ref on both is
    /// denied. The owner pays for the entries.
    pub fn deny_logic_refs(
        ctx: Context<DenyLogicRefs>,
        logic_refs: Vec<DeniedLogicRef>,
    ) -> Result<()> {
        let state = &mut ctx.accounts.pa_state;
        resize_account(
            &state.to_account_info(),
            PAStateAccount::space(state.depth(), state.denied_count() + logic_refs.len()),
            &ctx.accounts.authority.to_account_info(),
            &ctx.accounts.system_program.to_account_info(),
        )?;
        for DeniedLogicRef {
            logic_ref,
            consumed,
        } in logic_refs
        {
            require!(logic_ref != [0u8; 32], PAError::ZeroLogicRefNotAllowed);
            let denylist = state.denied_logic_refs_mut(consumed);
            require!(
                !denylist.contains(&logic_ref),
                PAError::LogicRefAlreadyDenied
            );
            denylist.push(logic_ref);
            emit_cpi!(LogicRefDenied {
                logic_ref,
                consumed
            });
        }
        Ok(())
    }

    /// Move the ownership to `new_owner`. Mirrors OwnableUpgradeable's
    /// `transferOwnership`: owner only, effective at once, the zero key
    /// refused (`OwnableInvalidOwner`), announced with
    /// `OwnershipTransferred`.
    pub fn transfer_ownership(ctx: Context<OwnerOnly>, new_owner: Pubkey) -> Result<()> {
        require!(new_owner != Pubkey::default(), PAError::OwnableInvalidOwner);
        let previous_owner = std::mem::replace(&mut ctx.accounts.pa_state.owner, new_owner);
        emit_cpi!(OwnershipTransferred {
            previous_owner,
            new_owner,
        });
        Ok(())
    }

    /// Give up the ownership for good. Mirrors OwnableUpgradeable's
    /// `renounceOwnership`: owner only; the owner becomes the zero key, so
    /// no owner-only instruction, `upgrade` included, can run again.
    pub fn renounce_ownership(ctx: Context<OwnerOnly>) -> Result<()> {
        let previous_owner = std::mem::take(&mut ctx.accounts.pa_state.owner);
        emit_cpi!(OwnershipTransferred {
            previous_owner,
            new_owner: Pubkey::default(),
        });
        Ok(())
    }

    /// Replace this program's code with the code in `buffer`. Mirrors the
    /// UUPS `upgradeToAndCall` pa-evm's owner calls: owner only
    /// (`_authorizeUpgrade`), announced with `Upgraded`, which names the
    /// new code by its executable hash as ERC1967's `Upgraded` names the new
    /// implementation. The buffer's authority must be the owner, who wrote
    /// it; the program hands it to its upgrade authority PDA, which signs the
    /// upgrade, and its rent goes to `spill`. The new code
    /// runs from the next slot, so a release that changes a layout ships a
    /// migration the owner runs after it.
    pub fn upgrade(ctx: Context<UpgradeProgram>) -> Result<()> {
        // The event first: the self-invocation that carries it must run this
        // code, which the loader replaces below.
        let implementation_hash = upgrade::executable_hash(&ctx.accounts.buffer.try_borrow_data()?)
            .ok_or(PAError::InvalidUpgradeBuffer)?;
        emit_cpi!(Upgraded {
            implementation_hash
        });
        upgrade::upgrade_program(
            &crate::ID,
            ctx.bumps.upgrade_authority,
            upgrade::UpgradeAccounts {
                program_data: &ctx.accounts.program_data.to_account_info(),
                program: &ctx.accounts.upgraded_program.to_account_info(),
                buffer: &ctx.accounts.buffer.to_account_info(),
                buffer_authority: &ctx.accounts.authority.to_account_info(),
                spill: &ctx.accounts.spill.to_account_info(),
                rent: &ctx.accounts.rent.to_account_info(),
                clock: &ctx.accounts.clock.to_account_info(),
                upgrade_authority: &ctx.accounts.upgrade_authority.to_account_info(),
                loader: &ctx.accounts.bpf_loader_upgradeable.to_account_info(),
            },
        )
    }

    /// Bring a state account in the previous schema version, which also
    /// stored the verifier router and the proof selector, to this one, which
    /// takes both from the build (`RISC_ZERO_VERIFIER_ROUTER`,
    /// `RISC_ZERO_VERIFIER_SELECTOR`), as pa-evm's implementation holds them
    /// as immutables. Announces the new version with `Initialized`: the
    /// counterpart of the call pa-evm's owner passes to `upgradeToAndCall`,
    /// run once by the owner, after the in-place upgrade and before any other
    /// instruction, which all refuse the previous version. It parses the
    /// previous layout rather than reinterpreting its bytes; the account
    /// shrinks, and keeps the rent it holds.
    pub fn migrate_state(ctx: Context<MigrateState>) -> Result<()> {
        let info = ctx.accounts.pa_state.to_account_info();
        require_keys_eq!(*info.owner, crate::ID, PAError::NotPreviousSchema);
        let state = {
            let data = info.try_borrow_data()?;
            let body = data
                .strip_prefix(PAStateAccount::DISCRIMINATOR)
                .ok_or(PAError::NotPreviousSchema)?;
            let previous = PreviousPAState::deserialize(&mut &body[..])
                .map_err(|_| PAError::NotPreviousSchema)?;
            require!(
                previous.schema_version == PREVIOUS_SCHEMA_VERSION,
                PAError::NotPreviousSchema
            );
            previous.migrate()
        };
        require_keys_eq!(
            ctx.accounts.authority.key(),
            state.owner,
            PAError::OwnableUnauthorizedAccount
        );
        info.resize(PAStateAccount::space(state.depth(), state.denied_count()))?;
        state.try_serialize(&mut &mut info.try_borrow_mut_data()?[..])?;
        // As OpenZeppelin's `reinitializer(n)`, once the body ran.
        emit_cpi!(Initialized {
            version: SCHEMA_VERSION.into(),
        });
        Ok(())
    }

    /// The release this build is. Mirrors pa-evm's `VERSION`: read from the
    /// deployed program (by simulation), it names the code an address runs,
    /// which an in-place upgrade changes.
    pub fn version(_ctx: Context<Version>) -> Result<String> {
        Ok(env!("CARGO_PKG_VERSION").to_string())
    }

    /// Close marker PDAs and reclaim their rent. Development tooling only.
    ///
    /// Deleting nullifier markers destroys replay protection, and re-initializing
    /// reuses the same `pa_state` address and therefore the same marker
    /// addresses, so previously spent nullifiers become spendable again. That is
    /// the point during development and must be impossible in production, so this
    /// instruction is absent unless `dev-teardown` is enabled.
    #[cfg(feature = "dev-teardown")]
    pub fn close_markers_batch<'info>(ctx: Context<'info, CloseMarkersBatch<'info>>) -> Result<()> {
        require!(ctx.accounts.pa_state.paused, PAError::ExpectedPause);
        let authority_info = ctx.accounts.authority.to_account_info();
        for marker in ctx.remaining_accounts {
            require!(marker.owner == &crate::ID, PAError::InvalidMarker);
            require!(marker.data_is_empty(), PAError::InvalidMarker);
            let marker_lamports = marker.lamports();
            **marker.lamports.borrow_mut() = 0;
            **authority_info.lamports.borrow_mut() = authority_info
                .lamports()
                .checked_add(marker_lamports)
                .unwrap();
            marker.assign(&anchor_lang::solana_program::system_program::ID);
        }
        msg!("Closed {} markers", ctx.remaining_accounts.len());
        Ok(())
    }

    /// Overwrite the state account's schema version. Development tooling only:
    /// lets the integration suite observe every instruction refuse a foreign
    /// version. Carries no version constraint, since like a migration it must
    /// accept one; the typed load works only because the byte flip keeps the layout.
    #[cfg(feature = "dev-teardown")]
    pub fn dev_set_schema_version(ctx: Context<DevSetSchemaVersion>, version: u8) -> Result<()> {
        ctx.accounts.pa_state.schema_version = version;
        msg!("PAState schema version set to {}", version);
        Ok(())
    }
}

/// Floor at 1 lamport because 0-lamport accounts can be garbage-collected.
fn marker_lamports(rent: &Rent) -> u64 {
    rent.minimum_balance(0).max(1)
}

/// Accounts needed for the verifier_router CPI.
struct VerifierAccounts<'info> {
    router_program_id: Pubkey,
    router: AccountInfo<'info>,
    verifier_entry: AccountInfo<'info>,
    verifier_program: AccountInfo<'info>,
}

/// Validate that an expiry slot falls within the configurable bounds.
fn validate_expiry_bounds(
    pa_state: &PAStateAccount,
    current_slot: u64,
    expires_slot: u64,
) -> Result<()> {
    let min_expires = current_slot.saturating_add(pa_state.min_expiry_slots);
    let max_expires = current_slot.saturating_add(pa_state.max_expiry_slots);
    require!(expires_slot >= min_expires, PAError::TxDataExpiryTooSoon);
    require!(expires_slot <= max_expires, PAError::TxDataExpiryTooLate);
    Ok(())
}

/// Reallocate PAState if tree growth is needed for the incoming commitments.
fn maybe_grow_account<'info>(
    pa_state_info: &AccountInfo<'info>,
    state: &PAStateAccount,
    num_commitments: usize,
    payer: &AccountInfo<'info>,
    system_program: &AccountInfo<'info>,
) -> Result<()> {
    let final_next_index = state.next_index.saturating_add(num_commitments as u64);
    let required_depth = required_depth_for_leaves(final_next_index);

    // merkle::push refuses more leaves than the deepest tree holds.
    let target_depth = required_depth.min(MAX_TREE_DEPTH);

    if target_depth <= state.depth() {
        return Ok(());
    }

    resize_account(
        pa_state_info,
        PAStateAccount::space(target_depth, state.denied_count()),
        payer,
        system_program,
    )?;
    msg!(
        "Reallocated PAState: depth {} -> {}",
        state.depth(),
        target_depth
    );
    Ok(())
}

/// Resize a program-owned account to `size`, `payer` topping up its rent
/// first.
fn resize_account<'info>(
    account: &AccountInfo<'info>,
    size: usize,
    payer: &AccountInfo<'info>,
    system_program: &AccountInfo<'info>,
) -> Result<()> {
    let minimum_balance = Rent::get()?.minimum_balance(size);
    let current_balance = account.lamports();
    if minimum_balance > current_balance {
        anchor_lang::system_program::transfer(
            CpiContext::new(
                system_program.key(),
                anchor_lang::system_program::Transfer {
                    from: payer.clone(),
                    to: account.clone(),
                },
            ),
            minimum_balance - current_balance,
        )?;
    }
    account.resize(size)?;
    Ok(())
}

/// The accounts a settlement acts on.
///
/// `remaining` layout:
///   [0..nullifier_count]  — nullifier marker PDAs (created by the settlement)
///   [nullifier_count..N]  — external call forwarder segments (program + CPI accounts),
///                           in the order the resources' calls run
///
/// Historical root marker PDAs are found by key scan, so they may appear at any index.
/// The marker for the root the settlement produces is `new_root_marker`, not part of
/// `remaining`; a settlement that creates nothing produces no root and takes no marker.
struct SettlementAccounts<'a, 'info> {
    pa_state: AccountInfo<'info>,
    payer: AccountInfo<'info>,
    system_program: AccountInfo<'info>,
    new_root_marker: Option<&'a AccountInfo<'info>>,
    remaining: &'a [AccountInfo<'info>],
    verifier: VerifierAccounts<'info>,
    events: events::EventCpi<'info>,
}

/// Shared settlement logic for settle and settle_from_txdata, in pa-evm's
/// `execute` order. For each action, pa-evm's `_processAction`: each
/// resource, in the order of the action's `resource_instances`, is checked
/// against the denylist for its kind; a consumed one's root is checked to be
/// historical and its nullifier is recorded, a created one's commitment is
/// added to the tree; then its forwarder calls run and its payload events are
/// emitted; then the action's ActionExecuted. After the actions the delta
/// proof is verified, then the aggregation proof's selector is checked and
/// the RISC Zero proof verified; if any commitment was added the tree's root
/// is computed and recorded with CommitmentTreeRootAdded, and
/// TransactionExecuted closes the settlement.
fn execute_settlement(
    state: &mut PAStateAccount,
    tx: &Transaction,
    accounts: SettlementAccounts<'_, '_>,
) -> Result<()> {
    let pa_state_key = accounts.pa_state.key;
    let events = &accounts.events;

    // The instance is the only proof-backed source of settlement data;
    // `require_aggregation` also rejects the ambiguous shape carrying both
    // base actions and an aggregation.
    let aggregation = tx
        .aggregation
        .as_ref()
        .ok_or_else(|| error!(PAError::AggregationRequired))?;
    let instance = arm_solana::journal::require_aggregation(tx).map_err(PAError::from)?;

    // A witness delta is prover-side private data; settling it would both
    // leak it on-chain and prove nothing. Reject before any other work.
    let delta_proof = match &tx.delta_proof {
        Delta::Proof(proof) => proof,
        Delta::Witness(_) => return Err(error!(PAError::ExpectedDeltaProof)),
    };

    require!(
        !instance.actions.is_empty(),
        PAError::EmptyTransactionNotAllowed
    );

    // The aggregation guest verifies compliance proofs against whatever
    // compliance VK the prover supplied; pinning it here is what ties the
    // settlement to *the* compliance circuit.
    require!(
        instance.compliance_vk == arm_core::constants::COMPLIANCE_VK,
        PAError::ComplianceVkMismatch
    );
    require!(
        state.is_kind_tree_root_accepted(&instance.kind_tree_root.into()),
        PAError::UnacceptedKindTreeRoot
    );

    let nullifier_count = settle::nullifier_count(instance);
    let mut nullifier_markers = accounts
        .remaining
        .get(..nullifier_count)
        .ok_or(PAError::InvalidTransactionData)?
        .iter();
    #[cfg(not(test))]
    let mut forwarder_segments =
        external_calls::ForwarderSegments::new(accounts.remaining, nullifier_count)?;

    let created_count = settle::resource_count(instance) - nullifier_count;
    maybe_grow_account(
        &accounts.pa_state,
        state,
        created_count,
        &accounts.payer,
        &accounts.system_program,
    )?;

    let ml = marker_lamports(&Rent::get()?);

    let mut historical_roots = root::HistoricalRoots::new(
        state.root,
        pa_state_key,
        accounts.remaining,
        nullifier_count,
    );

    for action in &instance.actions {
        let executed = settle::process_action(action, |resource| {
            require!(
                !state.is_logic_ref_denied(&resource.logic_ref().into(), resource.is_consumed()),
                PAError::ResourceWithDeniedLogicRef
            );
            match resource {
                AggregationResourceInstance::Consumed {
                    nullifier,
                    commitment_tree_root,
                    ..
                } => {
                    historical_roots.require_historical(commitment_tree_root)?;
                    let marker = nullifier_markers
                        .next()
                        .ok_or(PAError::InvalidTransactionData)?;
                    nullifier::check_and_create_nullifier_marker(
                        &crate::ID,
                        pa_state_key,
                        &(*nullifier).into(),
                        &accounts.payer,
                        marker,
                        &accounts.system_program,
                        ml,
                    )?;
                }
                AggregationResourceInstance::Created { commitment, .. } => {
                    merkle::push(state, *commitment)?;
                }
            }

            #[cfg(not(test))]
            forwarder_segments.execute(&resource.logic_ref(), resource.app_data(), events)?;
            emit_app_data_events(events, &resource.tag(), resource.app_data())
        })?;

        events.emit(&executed)?;
    }

    // pa-evm's `_verifyGlobalProofs`: the delta proof, then the aggregation
    // proof's selector, then the proof.
    arm_solana::delta::verify_delta_proof_with_instance(delta_proof, instance)
        .map_err(PAError::from)?;

    check_selector(&aggregation.proof, RISC_ZERO_VERIFIER_SELECTOR)?;
    let prepared = prepare_proof_for_verification(aggregation)?;

    msg!("Verifying aggregated proof via verifier_router");
    let verifier = &accounts.verifier;
    let cpi_accounts = verifier_router::cpi::accounts::Verify {
        router: verifier.router.clone(),
        verifier_entry: verifier.verifier_entry.clone(),
        verifier_program: verifier.verifier_program.clone(),
        system_program: accounts.system_program.clone(),
    };
    let cpi_ctx = CpiContext::new(verifier.router_program_id, cpi_accounts);
    verifier_router::cpi::verify(
        cpi_ctx,
        prepared.seal,
        prepared.image_id,
        prepared.journal_digest,
    )
    .map_err(|_| error!(PAError::VerifierRouterFailed))?;

    // A transaction that creates nothing leaves the tree, and so its latest
    // root, untouched: there is no new root to record, as pa-evm adds no root
    // when none was produced. Every settlement that appends commitments
    // retains its resulting root so that concurrently constructed
    // transactions stay valid as the tree advances; Solana cannot create an
    // undeclared account, so the marker is required then.
    if created_count == 0 {
        require!(accounts.new_root_marker.is_none(), PAError::RootPdaMismatch);
    } else {
        state.root = merkle::current_root(state).into();
        let new_root = state.root;
        let new_root_marker = accounts.new_root_marker.ok_or(PAError::RootPdaMismatch)?;
        root::create_root_marker(
            &crate::ID,
            pa_state_key,
            &new_root,
            &accounts.payer,
            new_root_marker,
            &accounts.system_program,
            ml,
        )?;
        events.emit(&CommitmentTreeRootAdded { root: new_root })?;
    }

    events.emit(&TransactionExecuted {
        transaction_id: arm_solana::delta::compute_delta_msg_hash(
            &arm_solana::delta::collect_roots(instance),
        ),
    })?;
    Ok(())
}

#[event_cpi]
#[derive(Accounts)]
pub struct Initialize<'info> {
    /// CHECK: The state account, which the seeds pin and `initialize`
    /// creates. As OpenZeppelin's `initializer`, an existing one refuses a
    /// second initialize, whoever signs it: the check comes before the
    /// signer's.
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump,
        constraint = pa_state.owner != &crate::ID @ PAError::InvalidInitialization
    )]
    pub pa_state: UncheckedAccount<'info>,

    #[account(mut)]
    pub payer: Signer<'info>,

    pub system_program: Program<'info, System>,

    /// This program's ProgramData, where the loader records the upgrade
    /// authority: the deployer, who alone initializes the adapter and hands
    /// the authority to `upgrade_authority`.
    #[account(
        mut,
        address = PROGRAM_DATA @ PAError::Unauthorized,
        constraint = program_data.upgrade_authority_address == Some(payer.key())
            @ PAError::Unauthorized
    )]
    pub program_data: Account<'info, ProgramData>,

    /// CHECK: The PDA that becomes the program's upgrade authority; the
    /// seeds pin it.
    #[account(seeds = [UPGRADE_AUTHORITY_SEED], bump)]
    pub upgrade_authority: UncheckedAccount<'info>,

    /// CHECK: The upgradeable loader, which the address pins.
    #[account(address = anchor_lang::solana_program::bpf_loader_upgradeable::ID)]
    pub bpf_loader_upgradeable: UncheckedAccount<'info>,

    /// CHECK: The router's verifier entry for the build's selector, which
    /// the seeds pin; `verifier_paused` reads it.
    #[account(
        seeds = [b"verifier", RISC_ZERO_VERIFIER_SELECTOR.as_ref()],
        bump,
        seeds::program = RISC_ZERO_VERIFIER_ROUTER,
    )]
    pub verifier_entry: UncheckedAccount<'info>,
}

/// The accounts of an instruction only the owner may call, as pa-evm's
/// `onlyOwner`.
#[event_cpi]
#[derive(Accounts)]
pub struct OwnerOnly<'info> {
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(constraint = authority.key() == pa_state.owner @ PAError::OwnableUnauthorizedAccount)]
    pub authority: Signer<'info>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct MigrateState<'info> {
    /// The owner the previous layout stores; the handler checks it, since
    /// the typed account cannot read the previous layout.
    pub authority: Signer<'info>,

    /// CHECK: The seeds pin the address; the handler requires this program
    /// as owner and the previous schema's layout, which the typed account
    /// cannot read.
    #[account(mut, seeds = [PA_STATE_SEED], bump)]
    pub pa_state: UncheckedAccount<'info>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct UpgradeProgram<'info> {
    #[account(
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(constraint = authority.key() == pa_state.owner @ PAError::OwnableUnauthorizedAccount)]
    pub authority: Signer<'info>,

    /// CHECK: This program's ProgramData, which the loader rewrites; the
    /// address pins it.
    #[account(mut, address = PROGRAM_DATA)]
    pub program_data: UncheckedAccount<'info>,

    /// CHECK: This program's account, which the loader requires writable;
    /// the address pins it.
    #[account(mut, address = crate::ID)]
    pub upgraded_program: UncheckedAccount<'info>,

    /// CHECK: The loader buffer holding the new code, whose authority the
    /// loader requires to be the owner, who signs; `executable_hash` refuses
    /// any other account.
    #[account(mut)]
    pub buffer: UncheckedAccount<'info>,

    /// CHECK: Receives the buffer's rent; any account.
    #[account(mut)]
    pub spill: UncheckedAccount<'info>,

    /// CHECK: The program's upgrade authority PDA, which signs the upgrade;
    /// the seeds pin it.
    #[account(seeds = [UPGRADE_AUTHORITY_SEED], bump)]
    pub upgrade_authority: UncheckedAccount<'info>,

    pub rent: Sysvar<'info, Rent>,
    pub clock: Sysvar<'info, Clock>,

    /// CHECK: The upgradeable loader, which the address pins.
    #[account(address = anchor_lang::solana_program::bpf_loader_upgradeable::ID)]
    pub bpf_loader_upgradeable: UncheckedAccount<'info>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct DenyLogicRefs<'info> {
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    /// The owner, which pays for the denylists' growth.
    #[account(
        mut,
        constraint = authority.key() == pa_state.owner @ PAError::OwnableUnauthorizedAccount
    )]
    pub authority: Signer<'info>,

    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Version {}

#[derive(Accounts)]
pub struct VerifierPauseStatus<'info> {
    /// CHECK: The router's verifier entry for the build's selector, which
    /// the seeds pin; `verifier_paused` reads it.
    #[account(
        seeds = [b"verifier", RISC_ZERO_VERIFIER_SELECTOR.as_ref()],
        bump,
        seeds::program = RISC_ZERO_VERIFIER_ROUTER,
    )]
    pub verifier_entry: UncheckedAccount<'info>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Settle<'info> {
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,

    /// CHECK: Validated at runtime against the root produced by this settlement.
    /// Cannot use a seeds constraint: the address depends on the resulting root,
    /// which is only known after commitments are appended. Absent when the
    /// settlement creates nothing and so produces no root.
    #[account(mut)]
    pub new_root_marker: Option<UncheckedAccount<'info>>,

    /// CHECK: The build's verifier router (`RISC_ZERO_VERIFIER_ROUTER`).
    #[account(address = RISC_ZERO_VERIFIER_ROUTER @ PAError::VerifierRouterFailed)]
    pub verifier_router_program: UncheckedAccount<'info>,

    /// CHECK: Router state PDA - validated by verifier_router during CPI.
    pub router: UncheckedAccount<'info>,

    /// CHECK: Verifier entry PDA - validated by verifier_router during CPI.
    pub verifier_entry: UncheckedAccount<'info>,

    /// CHECK: The groth16 verifier program - validated by verifier_router.
    pub verifier_program: UncheckedAccount<'info>,
}

#[event_cpi]
#[derive(Accounts)]
#[instruction(upload_id: u64)]
pub struct SettleFromTxData<'info> {
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(
        seeds = [TX_DATA_SEED, authority.key().as_ref(), &upload_id.to_le_bytes()],
        bump = tx_data.bump,
        has_one = authority @ PAError::Unauthorized
    )]
    pub tx_data: Account<'info, TxDataAccount>,

    #[account(mut)]
    pub authority: Signer<'info>,
    pub system_program: Program<'info, System>,

    /// CHECK: Validated at runtime against the root produced by this settlement.
    /// Cannot use a seeds constraint: the address depends on the resulting root,
    /// which is only known after commitments are appended. Absent when the
    /// settlement creates nothing and so produces no root.
    #[account(mut)]
    pub new_root_marker: Option<UncheckedAccount<'info>>,

    /// CHECK: The build's verifier router (`RISC_ZERO_VERIFIER_ROUTER`).
    #[account(address = RISC_ZERO_VERIFIER_ROUTER @ PAError::VerifierRouterFailed)]
    pub verifier_router_program: UncheckedAccount<'info>,

    /// CHECK: Router state PDA - validated by verifier_router during CPI.
    pub router: UncheckedAccount<'info>,

    /// CHECK: Verifier entry PDA - validated by verifier_router during CPI.
    pub verifier_entry: UncheckedAccount<'info>,

    /// CHECK: The groth16 verifier program - validated by verifier_router.
    pub verifier_program: UncheckedAccount<'info>,
    // remaining_accounts: nullifier PDAs + external call accounts
}

#[derive(Accounts)]
#[instruction(upload_id: u64, capacity: u32)]
pub struct TxDataInit<'info> {
    /// PAState for reading configurable expiry bounds.
    #[account(
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(
        init,
        payer = authority,
        space = TxDataAccount::space(capacity as usize),
        seeds = [TX_DATA_SEED, authority.key().as_ref(), &upload_id.to_le_bytes()],
        bump
    )]
    pub tx_data: Account<'info, TxDataAccount>,

    #[account(mut)]
    pub authority: Signer<'info>,

    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
#[instruction(upload_id: u64)]
pub struct TxDataWrite<'info> {
    #[account(
        mut,
        seeds = [TX_DATA_SEED, authority.key().as_ref(), &upload_id.to_le_bytes()],
        bump = tx_data.bump,
        has_one = authority @ PAError::Unauthorized
    )]
    pub tx_data: Account<'info, TxDataAccount>,

    pub authority: Signer<'info>,
}

#[derive(Accounts)]
#[instruction(upload_id: u64)]
pub struct TxDataClose<'info> {
    #[account(
        mut,
        seeds = [TX_DATA_SEED, authority.key().as_ref(), &upload_id.to_le_bytes()],
        bump = tx_data.bump,
        has_one = authority @ PAError::Unauthorized,
        close = refund
    )]
    pub tx_data: Account<'info, TxDataAccount>,

    pub authority: Signer<'info>,

    /// CHECK: Receives the rent refund. Must match tx_data.refund.
    #[account(mut, address = tx_data.refund)]
    pub refund: UncheckedAccount<'info>,
}

#[derive(Accounts)]
#[instruction(upload_id: u64)]
pub struct TxDataExtend<'info> {
    /// PAState for reading configurable expiry bounds.
    #[account(
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(
        mut,
        seeds = [TX_DATA_SEED, authority.key().as_ref(), &upload_id.to_le_bytes()],
        bump = tx_data.bump,
        has_one = authority @ PAError::Unauthorized
    )]
    pub tx_data: Account<'info, TxDataAccount>,

    pub authority: Signer<'info>,
}

#[derive(Accounts)]
#[instruction(upload_id: u64, authority: Pubkey)]
pub struct TxDataCloseExpired<'info> {
    #[account(
        mut,
        seeds = [TX_DATA_SEED, authority.as_ref(), &upload_id.to_le_bytes()],
        bump = tx_data.bump,
        close = refund
    )]
    pub tx_data: Account<'info, TxDataAccount>,

    /// Anyone can call, pays tx fee.
    pub payer: Signer<'info>,

    /// CHECK: Receives the rent refund. Must match tx_data.refund.
    #[account(mut, address = tx_data.refund)]
    pub refund: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct UpdateExpiryConfig<'info> {
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(constraint = authority.key() == pa_state.owner @ PAError::OwnableUnauthorizedAccount)]
    pub authority: Signer<'info>,
}

#[cfg(feature = "dev-teardown")]
#[derive(Accounts)]
pub struct CloseMarkersBatch<'info> {
    #[account(
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
        constraint = pa_state.schema_version == SCHEMA_VERSION
            @ PAError::UnsupportedStateSchema,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(
        mut,
        constraint = authority.key() == pa_state.owner @ PAError::OwnableUnauthorizedAccount
    )]
    pub authority: Signer<'info>,
}

#[cfg(feature = "dev-teardown")]
#[derive(Accounts)]
pub struct DevSetSchemaVersion<'info> {
    #[account(
        mut,
        seeds = [PA_STATE_SEED],
        bump = pa_state.bump,
    )]
    pub pa_state: Account<'info, PAStateAccount>,

    #[account(constraint = authority.key() == pa_state.owner @ PAError::OwnableUnauthorizedAccount)]
    pub authority: Signer<'info>,
}

// Four separate event structs with identical fields: each has its own name and
// so its own discriminator, enabling indexers to filter by payload category at
// the log-parsing level without decoding the event body. Every event's
// discriminator is `events::event_discriminator` of its signature, the name
// followed by its field types.

/// Mirrors pa-evm: `event ResourcePayload(bytes32 indexed tag, uint256 index,
/// bytes blob);`.
#[event(discriminator = &event_discriminator("ResourcePayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct ResourcePayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event DiscoveryPayload(bytes32 indexed tag, uint256
/// index, bytes blob);`.
#[event(discriminator = &event_discriminator("DiscoveryPayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct DiscoveryPayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event ExternalPayload(bytes32 indexed tag, uint256 index,
/// bytes blob);`.
#[event(discriminator = &event_discriminator("ExternalPayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct ExternalPayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event ApplicationPayload(bytes32 indexed tag, uint256
/// index, bytes blob);`.
#[event(discriminator = &event_discriminator("ApplicationPayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct ApplicationPayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event KindTreeRootUpdated(bytes32 indexed kindTreeRoot);`.
#[event(discriminator = &event_discriminator("KindTreeRootUpdated([u8;32])"))]
#[derive(Debug)]
pub struct KindTreeRootUpdated {
    pub kind_tree_root: [u8; 32],
}

/// Mirrors OpenZeppelin Pausable: `event Paused(address account);`.
#[event(discriminator = &event_discriminator("Paused(pubkey)"))]
#[derive(Debug)]
pub struct Paused {
    pub account: Pubkey,
}

/// Mirrors OpenZeppelin Pausable: `event Unpaused(address account);`.
#[event(discriminator = &event_discriminator("Unpaused(pubkey)"))]
#[derive(Debug)]
pub struct Unpaused {
    pub account: Pubkey,
}

/// Mirrors OpenZeppelin Ownable: `event OwnershipTransferred(address indexed
/// previousOwner, address indexed newOwner);`. The zero key stands for no
/// owner: the previous owner when `initialize` sets the first one, the new owner when `renounce_ownership` gives it up.
#[event(discriminator = &event_discriminator("OwnershipTransferred(pubkey,pubkey)"))]
#[derive(Debug)]
pub struct OwnershipTransferred {
    pub previous_owner: Pubkey,
    pub new_owner: Pubkey,
}

/// Mirrors OpenZeppelin Initializable: `event Initialized(uint64 version);`.
/// `initialize` announces the state's schema version.
#[event(discriminator = &event_discriminator("Initialized(u64)"))]
#[derive(Debug)]
pub struct Initialized {
    pub version: u64,
}

/// Mirrors ERC1967: `event Upgraded(address indexed implementation);`. A
/// Solana program keeps its address across upgrades, so the new code is
/// named by its executable hash: sha256 of the code without trailing zero
/// bytes, which `solana-verify get-program-hash` reports for the deployed
/// program.
#[event(discriminator = &event_discriminator("Upgraded([u8;32])"))]
#[derive(Debug)]
pub struct Upgraded {
    pub implementation_hash: [u8; 32],
}

/// Mirrors pa-evm: `event CommitmentTreeRootAdded(bytes32 root);`: the
/// empty tree's root at initialization, then the root each settlement that
/// appends commitments produces.
#[event(discriminator = &event_discriminator("CommitmentTreeRootAdded([u8;32])"))]
#[derive(Debug)]
pub struct CommitmentTreeRootAdded {
    pub root: [u8; 32],
}

/// A logic ref to add to a denylist, as pa-evm's `DeniedLogicRef`:
/// `consumed` names the denylist for consumed resources, else the one for
/// created resources.
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct DeniedLogicRef {
    pub logic_ref: [u8; 32],
    pub consumed: bool,
}

/// Mirrors pa-evm: `event LogicRefDenied(bytes32 indexed logicRef, bool
/// consumed);`.
#[event(discriminator = &event_discriminator("LogicRefDenied([u8;32],bool)"))]
#[derive(Debug)]
pub struct LogicRefDenied {
    pub logic_ref: [u8; 32],
    pub consumed: bool,
}

/// Mirrors pa-evm: `event ActionExecuted(bytes32 actionTreeRoot,
/// bytes32[] nullifiers, bytes32[] consumedLogicRefs, bytes32[] commitments,
/// bytes32[] createdLogicRefs);`. The commitments are appended to the tree in
/// the order listed, action after action.
#[event(discriminator = &event_discriminator(
    "ActionExecuted([u8;32],vec<[u8;32]>,vec<[u8;32]>,vec<[u8;32]>,vec<[u8;32]>)"
))]
#[derive(Debug)]
pub struct ActionExecuted {
    pub action_tree_root: [u8; 32],
    pub nullifiers: Vec<[u8; 32]>,
    pub consumed_logic_refs: Vec<[u8; 32]>,
    pub commitments: Vec<[u8; 32]>,
    pub created_logic_refs: Vec<[u8; 32]>,
}

/// Mirrors pa-evm: `event TransactionExecuted(bytes32 indexed transactionId);`,
/// the Keccak-256 hash of the concatenated action tree roots: the message the
/// delta proof signs, unique per transaction and known to the sender before
/// submission.
#[event(discriminator = &event_discriminator("TransactionExecuted([u8;32])"))]
#[derive(Debug)]
pub struct TransactionExecuted {
    pub transaction_id: [u8; 32],
}

/// Mirrors pa-evm: `event ForwarderCallExecuted(address indexed
/// untrustedForwarder, bytes input, bytes output);`.
#[event(discriminator = &event_discriminator("ForwarderCallExecuted(pubkey,bytes,bytes)"))]
#[derive(Debug)]
pub struct ForwarderCallExecuted {
    pub untrusted_forwarder: Pubkey,
    pub input: Vec<u8>,
    pub output: Vec<u8>,
}

/// Whether the router has emergency-stopped the verifier it routes this
/// build's selector to: the `estopped` flag of `entry`, the router's verifier
/// entry `["verifier", RISC_ZERO_VERIFIER_SELECTOR]` (the accounts' seeds pin
/// it), as pa-evm's `riscZeroVerifierPaused()` asks the router.
fn verifier_paused(entry: &AccountInfo) -> Result<bool> {
    require_keys_eq!(
        *entry.owner,
        RISC_ZERO_VERIFIER_ROUTER,
        PAError::InvalidVerifierEntry
    );
    let data = entry.try_borrow_data()?;
    let entry = verifier_router::accounts::VerifierEntry::try_deserialize(&mut &data[..])
        .map_err(|_| error!(PAError::InvalidVerifierEntry))?;
    Ok(entry.estopped)
}

fn emit_app_data_events(
    events: &events::EventCpi,
    tag: &arm_core::Digest,
    app_data: &arm_core::logic_instance::AppData,
) -> Result<()> {
    let tag_bytes: [u8; 32] = (*tag).into();

    macro_rules! emit_payloads {
        ($payloads:expr, $Event:ident) => {
            for (i, payload) in $payloads.iter().enumerate() {
                if payload.deletion_criterion == DELETION_CRITERION_NEVER {
                    events.emit(&$Event {
                        tag: tag_bytes,
                        index: U256::from(i),
                        blob: arm_core::utils::words_to_bytes(&payload.blob).to_vec(),
                    })?;
                }
            }
        };
    }

    emit_payloads!(app_data.resource_payload, ResourcePayload);
    emit_payloads!(app_data.discovery_payload, DiscoveryPayload);
    emit_payloads!(app_data.external_payload, ExternalPayload);
    emit_payloads!(app_data.application_payload, ApplicationPayload);
    Ok(())
}
