//! Tests TxDataAccount write semantics in isolation (without Anchor context).

use crate::error::PAError;
use crate::tests::utils::make_txdata;

#[test]
fn test_txdata_write_sequential() {
    let mut txdata = make_txdata(100, 1000);

    txdata.write_chunk(0, &[1, 2, 3, 4]).unwrap();
    assert_eq!(txdata.written_len, 4);

    txdata.write_chunk(4, &[5, 6, 7, 8]).unwrap();
    assert_eq!(txdata.written_len, 8);
}

#[test]
fn test_txdata_write_overwrites() {
    let mut txdata = make_txdata(100, 1000);

    txdata.write_chunk(0, &[1, 2, 3, 4]).unwrap();
    txdata.write_chunk(0, &[5, 6, 7, 8]).unwrap();
    assert_eq!(txdata.written_len, 4);
    assert_eq!(&txdata.payload[..4], &[5, 6, 7, 8]);
}

#[test]
fn test_txdata_write_with_gap() {
    let mut txdata = make_txdata(100, 1000);
    txdata.write_chunk(0, &[1, 2, 3, 4]).unwrap();
    txdata.write_chunk(10, &[5, 6, 7, 8]).unwrap();
    assert_eq!(txdata.written_len, 14);
}

#[test]
fn test_txdata_read_payload() {
    let mut txdata = make_txdata(8, 1000);
    let data = [1, 2, 3, 4, 5, 6, 7, 8];
    txdata.write_chunk(0, &data).unwrap();
    assert_eq!(&txdata.payload[..txdata.written_len as usize], &data);
}

#[test]
fn test_txdata_bounds_exceeded() {
    let mut txdata = make_txdata(4, 1000);
    let result = txdata.write_chunk(0, &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(matches!(result, Err(PAError::TxDataBoundsExceeded)));
}
