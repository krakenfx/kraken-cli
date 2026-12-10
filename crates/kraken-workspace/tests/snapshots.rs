//! Snapshot pins for every serialized workspace contract. These wire shapes
//! are what agents and scripts parse; a diff here is a deliberate contract
//! change, reviewed via `cargo insta review`, never an accident.

#![allow(clippy::unwrap_used)]

use chrono::{TimeZone, Utc};
use insta::assert_snapshot;
use kraken_workspace::{
    AssetBalance, ListedWorkspace, WORKSPACE_VERSION, WorkspaceBalances, WorkspaceManifest,
    WorkspaceMode, WorkspaceOverview,
    receipt::{OrderReceipt, PaperFill, ReceiptCore, ReceiptStatus, TradeMode},
};
use rust_decimal_macros::dec;

/// serde_json's own text: insta's JSON writer cannot print the exact numbers
/// `arbitrary_precision` keeps.
fn json_text(value: impl serde::Serialize) -> String {
    serde_json::to_string_pretty(&value).unwrap()
}

fn manifest() -> WorkspaceManifest {
    WorkspaceManifest {
        workspace_version: WORKSPACE_VERSION.to_string(),
        cli_version: "0.0.0-test".to_string(),
        name: "btc-momentum".to_string(),
        capital: dec!(10000),
        currency: "USD".to_string(),
        mode: WorkspaceMode::Paper,
        fees: kraken_paper::spot::FeeRates::DEFAULT,
        slippage_rate: dec!(0),
        allowed_pairs: Some(vec!["BTC/USD".to_string(), "ETH/USD".to_string()]),
        created_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
    }
}

#[test]
fn workspace_manifest_wire_shape_is_pinned() {
    assert_snapshot!(json_text(manifest()));
}

/// The 1.0 key set, as a literal: an accidental rename or reorder of the
/// serialized fields must fail loud, independent of the snapshot file.
#[test]
fn manifest_1_0_keys_are_pinned() {
    let value = serde_json::to_value(manifest()).unwrap();
    let keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    // Struct-declaration order since serde_json preserve_order;
    // previously the alphabetical BTreeMap accident. Existing manifests parse
    // unchanged — JSON key order is not meaningful to the reader.
    assert_eq!(
        keys,
        [
            "workspace_version",
            "cli_version",
            "name",
            "capital",
            "currency",
            "mode",
            "maker_fee_rate",
            "taker_fee_rate",
            "slippage_rate",
            "allowed_pairs",
            "created_at",
        ]
    );
}

/// A 0.5.x manifest names one rate; it charges both roles, with no migration.
#[test]
fn a_0_5_x_manifest_reads_its_one_rate_as_both() {
    let stored = r#"{"workspace_version":"1.0","cli_version":"0.5.1","name":"btc","capital":"10000","currency":"USD","mode":"paper","fee_rate":"0.0026","slippage_rate":"0","allowed_pairs":null,"created_at":"2026-01-01T00:00:00Z"}"#;
    let manifest: WorkspaceManifest = serde_json::from_str(stored).unwrap();
    let rate = kraken_paper::Rate::try_from(dec!(0.0026)).unwrap();
    assert_eq!(manifest.fees, kraken_paper::spot::FeeRates::flat(rate));
}

#[test]
fn listed_workspaces_include_the_synthesized_default_row() {
    let rows = vec![
        ListedWorkspace {
            name: "default".to_string(),
            mode: WorkspaceMode::Live,
            capital: None,
            currency: None,
            created_at: None,
            damaged: None,
        },
        ListedWorkspace {
            name: "btc-momentum".to_string(),
            mode: WorkspaceMode::Paper,
            capital: Some(dec!(10000)),
            currency: Some("USD".to_string()),
            created_at: Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()),
            damaged: None,
        },
    ];
    assert_snapshot!(json_text(rows));
}

#[test]
fn workspace_overview_wire_shape_is_pinned() {
    let overview: WorkspaceOverview = manifest().into();
    assert_snapshot!(json_text(overview));
}

#[test]
fn balances_wire_shape_is_pinned() {
    let balances = WorkspaceBalances {
        workspace: "btc-momentum".to_string(),
        mode: WorkspaceMode::Paper,
        balances: [
            (
                "USD".to_string(),
                AssetBalance {
                    total: dec!(9500.50),
                    reserved: dec!(120.25),
                    available: dec!(9380.25),
                },
            ),
            (
                "BTC".to_string(),
                AssetBalance {
                    total: dec!(0.01),
                    reserved: dec!(0),
                    available: dec!(0.01),
                },
            ),
        ]
        .into_iter()
        .collect(),
    };
    assert_snapshot!(json_text(balances));
}

fn receipt_core(mode: TradeMode, status: ReceiptStatus) -> ReceiptCore {
    ReceiptCore {
        mode,
        status,
        order_id: Some("OTEST1-RCPT0-000001".to_string()),
        pair: "BTC/USD".to_string(),
        side: kraken_core::OrderSide::Buy,
        order_type: kraken_core::OrderType::Limit,
        volume: dec!(0.01),
        price: Some(dec!(50000)),
    }
}

#[test]
fn paper_order_receipt_wire_shape_is_pinned() {
    assert_snapshot!(json_text(OrderReceipt {
        core: receipt_core(TradeMode::Paper, ReceiptStatus::Filled),
        venue: None,
        paper: Some(PaperFill {
            trade_id: "PAPER-00002".to_string(),
            fee: dec!(1.3),
            cost: dec!(500),
        }),
        cost: None,
    }));
}

#[test]
fn live_order_receipt_wire_shape_is_pinned() {
    assert_snapshot!(json_text(OrderReceipt {
        core: receipt_core(TradeMode::Live, ReceiptStatus::Submitted),
        venue: Some(serde_json::json!({
            "descr": { "order": "buy 0.01000000 XBTUSD @ limit 50000.0" },
            "txid": ["OTEST1-RCPT0-000001"]
        })),
        paper: None,
        cost: None,
    }));
}

mod proptests {
    use super::*;
    use proptest::prelude::*;
    use rust_decimal::Decimal;

    proptest! {
        /// Digit-exactness is the law for money: any capital survives the
        /// serde round trip byte-for-byte.
        #[test]
        fn manifest_round_trips_through_serde(mantissa in 1i64..=i64::MAX, scale in 0u32..=9) {
            let mut subject = manifest();
            subject.capital = Decimal::new(mantissa, scale);
            let json = serde_json::to_string(&subject).unwrap();
            let back: WorkspaceManifest = serde_json::from_str(&json).unwrap();
            prop_assert_eq!(back, subject);
        }
    }
}
