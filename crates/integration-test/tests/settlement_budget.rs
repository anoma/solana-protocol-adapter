//! The budget the anchor suite settles under (`tests/utils/settlementBudget.json`)
//! is the one the published client's settlement transactions state, so a
//! settlement that outgrows what a real submitter states fails the suite; and
//! its uploads write the client's chunks under the client's upload budget.

use anoma_pa_solana_client::{
    MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES, SETTLE_COMPUTE_UNIT_LIMIT, SETTLE_HEAP_FRAME_BYTES,
    TXDATA_CHUNK_SIZE, UPLOAD_COMPUTE_UNIT_LIMIT,
};

#[test]
fn anchor_suite_settles_under_the_clients_budget() {
    let budget: serde_json::Value = serde_json::from_str(include_str!(
        "../../../solana-pa-prototype/tests/utils/settlementBudget.json"
    ))
    .expect("settlementBudget.json is JSON");
    let field = |name: &str| {
        budget[name]
            .as_u64()
            .unwrap_or_else(|| panic!("settlementBudget.json has no integer {name}: {budget}"))
    };
    assert_eq!(
        field("computeUnitLimit"),
        u64::from(SETTLE_COMPUTE_UNIT_LIMIT),
        "the client's SETTLE_COMPUTE_UNIT_LIMIT"
    );
    assert_eq!(
        field("heapFrameBytes"),
        u64::from(SETTLE_HEAP_FRAME_BYTES),
        "the client's SETTLE_HEAP_FRAME_BYTES"
    );
    assert_eq!(
        field("loadedAccountsDataSizeBytes"),
        u64::from(MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES),
        "the client's MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES"
    );
    assert_eq!(
        field("uploadComputeUnitLimit"),
        u64::from(UPLOAD_COMPUTE_UNIT_LIMIT),
        "the client's UPLOAD_COMPUTE_UNIT_LIMIT"
    );
    assert_eq!(
        field("txdataChunkSize"),
        TXDATA_CHUNK_SIZE as u64,
        "the client's TXDATA_CHUNK_SIZE"
    );
}
