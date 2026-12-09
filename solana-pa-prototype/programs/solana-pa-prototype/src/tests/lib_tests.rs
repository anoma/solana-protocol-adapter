use crate::state::{PAStateAccount, TxDataAccount};

mod governance_tests {
    use super::*;

    #[test]
    fn test_pa_state_account_space_calculation() {
        // Schema version 5: the 32-byte owner after the bump, no verifier
        // router or selector, and the two denylists' 4-byte lengths after
        // the fields.
        assert_eq!(PAStateAccount::INITIAL_SPACE, 144);
        assert_eq!(PAStateAccount::MAX_SPACE, 1200);
        assert_eq!(PAStateAccount::space(1, 0), 176);
        assert_eq!(PAStateAccount::space(2, 0), 208);
        assert_eq!(PAStateAccount::space(32, 0), 1168);
        // The tree of 2^32 leaves, the deepest, is 33 levels deep.
        assert_eq!(PAStateAccount::space(33, 0), 1200);
        // Each denylist entry adds its 32 bytes.
        assert_eq!(PAStateAccount::space(1, 2), 176 + 64);
    }

    #[test]
    fn test_tx_data_account_space_calculation() {
        // discriminator(8) + bump(1) + authority(32) + refund(32) +
        // written_len(4) + expires_slot(8) + payload length prefix(4)
        assert_eq!(TxDataAccount::space(0), 89);
        assert_eq!(TxDataAccount::space(1000), 1089);
    }
}

mod txdata_expiry_bounds_tests {
    use crate::tests::utils::{assert_anchor_err, create_test_pa_state};
    use crate::validate_expiry_bounds;

    #[test]
    fn validate_expiry_bounds_accepts_exactly_the_configured_window() {
        let state = create_test_pa_state();
        let slot = 1_000;
        let min = slot + state.min_expiry_slots;
        let max = slot + state.max_expiry_slots;
        assert!(
            validate_expiry_bounds(&state, slot, min).is_ok(),
            "the earliest allowed slot"
        );
        assert!(
            validate_expiry_bounds(&state, slot, max).is_ok(),
            "the latest allowed slot"
        );
        assert_anchor_err!(
            validate_expiry_bounds(&state, slot, min - 1),
            TxDataExpiryTooSoon
        );
        assert_anchor_err!(
            validate_expiry_bounds(&state, slot, max + 1),
            TxDataExpiryTooLate
        );
    }

    /// Near the end of the slot range both bounds saturate at u64::MAX
    /// instead of overflowing: the last slot is accepted, an earlier one
    /// below the minimum is refused.
    #[test]
    fn validate_expiry_bounds_saturates_near_the_last_slot() {
        let state = create_test_pa_state();
        let slot = u64::MAX - 50;
        assert!(
            state.min_expiry_slots > 50,
            "the minimum must reach past u64::MAX here"
        );
        assert!(validate_expiry_bounds(&state, slot, u64::MAX).is_ok());
        assert_anchor_err!(
            validate_expiry_bounds(&state, slot, u64::MAX - 1),
            TxDataExpiryTooSoon
        );
    }
}

mod settle_order_tests {
    use crate::error::PAError;
    use crate::events::ActionExecuted;
    use crate::settle::process_action;
    use crate::tests::utils::{consumed, created};
    use arm_core::aggregation_instance::{ActionAggregated, AggregationResourceInstance};
    use arm_core::Digest;

    /// An action whose list interleaves the kinds: created, consumed, created,
    /// consumed.
    fn interleaved_action() -> ActionAggregated {
        ActionAggregated {
            resource_instances: vec![created(1), consumed(2), created(3), consumed(4)],
            delta_x: [0u32; 8],
            delta_y: [0u32; 8],
            action_tree_root: Digest::from_bytes([5u8; 32]),
        }
    }

    /// The settlement takes an action's resources in the order of its list,
    /// as pa-evm's `_processAction`: each resource's checks, nullifier or
    /// commitment, forwarder calls and payload events run when
    /// `process_action` visits it, so they follow that order, and
    /// ActionExecuted holds each kind in list order.
    #[test]
    fn process_action_visits_the_resources_in_list_order_as_pa_evm() {
        let action = interleaved_action();

        let mut visited = Vec::new();
        let executed = process_action(&action, |resource| {
            visited.push((resource.is_consumed(), resource.tag()));
            Ok(())
        })
        .unwrap();

        let tag = |byte: u8| Digest::from_bytes([byte; 32]);
        assert_eq!(
            visited,
            vec![
                (false, tag(1)),
                (true, tag(2)),
                (false, tag(3)),
                (true, tag(4))
            ],
            "resources visited, as (consumed, tag), in list order"
        );
        let expected = ActionExecuted {
            action_tree_root: [5u8; 32],
            nullifiers: vec![[2u8; 32], [4u8; 32]],
            consumed_logic_refs: vec![[102u8; 32], [104u8; 32]],
            commitments: vec![[1u8; 32], [3u8; 32]],
            created_logic_refs: vec![[101u8; 32], [103u8; 32]],
        };
        assert_eq!(
            borsh::to_vec(&executed).unwrap(),
            borsh::to_vec(&expected).unwrap(),
            "ActionExecuted: {executed:?}, expected {expected:?}"
        );
    }

    /// A resource that fails its checks aborts the action where it stands, as
    /// pa-evm's revert inside the loop: the resources before it were
    /// processed, none after it is.
    #[test]
    fn process_action_stops_at_the_first_failing_resource() {
        let action = interleaved_action();
        let failing = action.resource_instances[2].tag();

        let mut visited = Vec::new();
        let result = process_action(&action, |resource| {
            visited.push(resource.tag());
            if resource.tag() == failing {
                return Err(PAError::NonExistingRoot.into());
            }
            Ok(())
        });

        assert!(result.is_err(), "the failing resource fails the action");
        assert_eq!(
            visited,
            action.resource_instances[..3]
                .iter()
                .map(AggregationResourceInstance::tag)
                .collect::<Vec<_>>(),
            "the resources up to the failing one are visited, in list order"
        );
    }
}

/// pa-evm's `riscZeroVerifierPaused()`, which its initializer also checks:
/// the router's verifier entry for the build's selector says whether the
/// router has emergency-stopped that verifier, and only that entry is read.
mod verifier_pause_tests {
    use crate::tests::utils::{assert_anchor_err, make_account_info_with_data};
    use crate::verifier_router::accounts::VerifierEntry;
    use crate::{verifier_paused, RISC_ZERO_VERIFIER_ROUTER, RISC_ZERO_VERIFIER_SELECTOR};
    use anchor_lang::prelude::*;

    fn entry_key() -> Pubkey {
        Pubkey::find_program_address(
            &[b"verifier", &RISC_ZERO_VERIFIER_SELECTOR],
            &RISC_ZERO_VERIFIER_ROUTER,
        )
        .0
    }

    fn entry_data(estopped: bool) -> Vec<u8> {
        let mut data = Vec::new();
        VerifierEntry {
            selector: RISC_ZERO_VERIFIER_SELECTOR,
            verifier: Pubkey::new_unique(),
            estopped,
        }
        .try_serialize(&mut data)
        .expect("VerifierEntry serializes");
        data
    }

    #[test]
    fn reads_the_estop_of_the_entry_for_the_builds_selector() {
        let key = entry_key();
        for estopped in [false, true] {
            make_account_info_with_data!(entry, &key, owner: &RISC_ZERO_VERIFIER_ROUTER,
                lamports: 1, data: entry_data(estopped), signer: false, writable: false, executable: false);
            assert_eq!(
                verifier_paused(&entry).expect("the build's entry is read"),
                estopped,
                "verifier_paused must report the entry's estop flag"
            );
        }
    }

    #[test]
    fn refuses_an_entry_another_program_owns() {
        let impostor = Pubkey::new_unique();
        let key = entry_key();
        make_account_info_with_data!(entry, &key, owner: &impostor,
            lamports: 1, data: entry_data(false), signer: false, writable: false, executable: false);
        assert_anchor_err!(verifier_paused(&entry), InvalidVerifierEntry);
    }
}
