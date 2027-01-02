//! 시나리오 ID와 변형명마다 정확히 한 번의 실행과 비어 있지 않은 관측열을 요구한다.
//! 슬롯 순서는 무관하지만 관측값은 순서와 개수까지 일치해야 한다.
//! verify_plan은 사례별 고정 목록으로 기대와 실행에서 함께 빠진 슬롯도 검출한다.

use std::collections::BTreeMap;
use std::fmt::Debug;

pub type Slot = (&'static str, &'static str);

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Missing,
    Duplicate,
    Mismatch,
}

pub struct Group<T>(Vec<(Slot, Vec<T>)>);

impl<T> Group<T> {
    pub fn run(&mut self, slot: Slot, observe: impl FnOnce() -> Vec<T>) {
        let actual = observe();
        self.0.push((slot, actual));
    }
}

pub fn verify<T: Eq + Debug>(
    expected: &[(Slot, &[T])],
    collect: impl FnOnce(&mut Group<T>),
) -> Result<(), Error> {
    if expected.is_empty() {
        return Err(Error::Missing);
    }

    let mut pending = BTreeMap::new();
    for &(slot, values) in expected {
        if values.is_empty() {
            return Err(Error::Missing);
        }
        if pending.insert(slot, Some(values)).is_some() {
            return Err(Error::Duplicate);
        }
    }

    let mut group = Group(Vec::new());
    collect(&mut group);

    for (slot, actual) in group.0 {
        // 비교한 키를 남겨 중복 실행과 미등록 슬롯을 구별한다.
        let entry = pending.get_mut(&slot).ok_or(Error::Mismatch)?;
        let wanted = entry.take().ok_or(Error::Duplicate)?;
        if actual.is_empty() {
            return Err(Error::Missing);
        }
        if actual.as_slice() != wanted {
            return Err(Error::Mismatch);
        }
    }

    if pending.values().any(Option::is_some) {
        return Err(Error::Missing);
    }
    Ok(())
}

pub fn verify_plan<T: Eq + Debug>(
    name: &str,
    expected: &[(Slot, &[T])],
    collect: impl FnOnce(&mut Group<T>),
) -> Result<(), Error> {
    use std::collections::BTreeSet;

    // 기대 목록과 독립된 사례별 필수 슬롯이다.
    let plan: &'static [(&'static str, &'static str)] = match name {
        "rt_start" => &[("I07", "stop_before_start verified_replay")],
        "interface::lookup" => &[
            ("I01", "recover_selected two_candidates"),
            ("I02", "hidden_and_absent list_detail_only move_detail_only"),
            (
                "I03",
                "disabled duplicate_name explicit_routes foreign_audience foreign_generation installed_alone installed_and_static unreviewed unsupported_version withdraw_dynamic withdraw_static wrong_adapter wrong_build",
            ),
            (
                "I04",
                "byte_limit count_limit extra_key extra_name short_detail",
            ),
        ],
        "interface::input" => &[
            (
                "I05",
                "body_key damaged_after_start duplicate_item envelope_only expired_list field_shape invalid_stamp list_boundary missing_key negative_size no_lease outside_volume oversized_item reordered same_volume stale_list_generation stale_move_generation too_many_items zero_key",
            ),
            (
                "I06",
                "clock_unavailable exclusive_unavailable need_cleared need_retained parent_replaced policy_revoked program_replaced sync_unsupported",
            ),
        ],
        "interface::replay" => &[
            (
                "I07",
                "action_reuse changed_destination changed_input different_pending_item first_admitted foreign_owner prepared_status same_body_new_key same_pending_item second_admitted unsupported_implementation",
            ),
            (
                "I08",
                "copy_clock_unknown copy_confirmation_unknown copy_deadline copy_late lost_verification_reply missing_copy_checkpoint move_interruption old_grant_retry prepared_interruption remove_boot_changed remove_clock_regressed remove_deadline remove_late remove_sync_failed started_retry window_edges",
            ),
            (
                "I09",
                "both_absent copies_without_sync policy_after_copy policy_before_copy remove_before_policy remove_before_stop stop_after_copy stop_before_copy stop_before_start",
            ),
        ],
        "interface::end" => &[
            (
                "I10",
                "exact_cumulative missing_final_meter model_change pre_settlement_image purpose_limit regressed_meter restart_with_hold retry_limit split_task task_limit verification_reads",
            ),
            (
                "I11",
                "changed_after_verified false_success missing_evidence pinned_evidence wrong_action wrong_bytes wrong_item wrong_status",
            ),
            (
                "I12",
                "confirmed_tail empty_old_image failed_first_write marker_then_stop missing_control remove_pending reregister_partial stop_then_marker unconfirmed_tail wrong_control_schema",
            ),
        ],
        "trust::modes" => &[
            ("CAP01", "autonomous balanced conservative"),
            (
                "CAP02",
                "dynamic_revoked input_revoked missing_static static_revoked two_inputs",
            ),
            (
                "CAP03",
                "declined empty_fields empty_recipient expired fields once recipient silent window withdrawn",
            ),
            ("CAP04", "autonomous balanced conservative"),
            ("CAP05", "after_approval before_approval"),
        ],
        "trust::seal" => &[
            (
                "CAP06",
                "community debian identities incomplete_proofs missing_dependency official review_withdrawn source_blocks unknown_hook zero_identity",
            ),
            (
                "CAP07",
                "late_parent missing_edge post_inspection_build post_inspection_proof two_versions",
            ),
            ("CAP08", "changed excess pinned short"),
            (
                "CAP09",
                "configuration delegation_expired proof_lost sealed_proof_lost",
            ),
        ],
        "trust::cutoff" => &[
            (
                "CAP10",
                "child_caps child_complete child_overrun child_regression retry_complete retry_exhausted retry_need_gone unpinned",
            ),
            (
                "CAP11",
                "held late_audit missing_effect natural negative_ack no_ack no_meter partial verified wrong_charge wrong_late wrong_receipt",
            ),
            (
                "CAP12",
                "broker_start_first broker_stop_first cancel_first cancel_receiving cancel_second checkpoint_not_run checkpoint_unknown narrow_first narrow_receiving narrow_second remove_first remove_receiving remove_second revoke_first revoke_second stop_first stop_receiving stop_second",
            ),
        ],
        "trust::settle" => &[
            (
                "CAP13",
                "copy_confirmed copy_unconfirmed lost_delivery_ack lost_delivery_meter lost_supplier_ack remove_confirmed remove_unconfirmed",
            ),
            (
                "CAP14",
                "disconnected history_gap old_replica old_replica_stopped policy_unreadable reverse_gap",
            ),
            ("CAP15", "revoked_prior unqualified_prior valid_prior"),
            (
                "CAP16",
                "incomplete_result missing_result resolved wrong_build wrong_publication wrong_result",
            ),
        ],
        "space::need" => &[
            ("S01", "forecast urgent"),
            ("S02", "held held_interrupt natural"),
            ("S03", "list_only protected_only"),
        ],
        "space::cut" => &[
            ("S04", "held_delayed post_only reboot_before_record"),
            (
                "S05",
                "correct_after_copy correct_before_copy invalidate_order missing_control old_control stop_order stopped_wakes",
            ),
            (
                "S06",
                "absent_both copy_call copy_durable copy_sync_loss remove_call remove_durable remove_sync_loss unsupported_sync",
            ),
            ("S07", "prepare_failure prepared_cut started_cut_retry"),
        ],
        "space::keys" => &[
            (
                "S08",
                "competing_starts delivery_replay destination_and_overlap observation_conflict",
            ),
            (
                "S09",
                "after_copy before_start policy_order schedule_after_copy schedule_missing window_replaced",
            ),
        ],
        "space::cost" => &[
            (
                "S10",
                "copy_unmetered eleven_and_urgent failed_reads late_binding meter_debt model_replacement purpose_split retry_limit retry_recheck task_split twelve",
            ),
            ("S11", "extra_field idle timeout"),
        ],
        "space::outcome" => &[
            ("S12", "benefit_evidence content_mismatch regrowth"),
            ("S13", "deleted_index read_failure revision_rejected"),
            (
                "S14",
                "deletion_order foreign_image goal_block_first goal_commit_first invalidated_tail lost_response migration_marker revision_order stale_image stop_confirmed_cas stop_pending_cas unconfirmed_tail write_failure",
            ),
        ],
        "moves::clock" => &[
            ("X01", "A B C D E calls durable preconditions records"),
            ("X02", "A B C D E calls durable preconditions records"),
        ],
        "moves::ledger" => &[("X03", "A B cas checkpoints latest migration")],
        "moves::lineage" => &[
            (
                "X04",
                "A B orders restore retired-replay revision start-fence",
            ),
            (
                "X05",
                "A B cas checkpoints latest migration orders restore revision start-fence",
            ),
            ("X06", "A B cas checkpoints latest migration"),
        ],
        "revocation::fence" => &[
            ("X07", "A B"),
            ("X08", "A B"),
            ("X09", "A B"),
            ("X10", "A B C D"),
        ],
        "revocation::graph" => &[
            ("X11", "A B C"),
            ("X12", "A B C D E F G H"),
            ("X13", "A B C D"),
        ],
        "revocation::purge" => &[
            ("X14", "A B C"),
            ("X15", "action-only goal-close partial terminal"),
        ],
        "goals::recheck" => &[
            (
                "X16",
                "A B B-P0 B-Review C D-after D-before boundaries expired invalidation",
            ),
            ("X17", "A B C D E F"),
        ],
        "goals::identity" => &[
            (
                "X18",
                "body collection_id delivery_id new_cause new_id observed_at reboot received_at same sequence value",
            ),
            ("X19", "A B partial unknown"),
        ],
        "goals::cap" => &[
            ("X20", "A B C C-extra C-reservation D"),
            (
                "X21",
                "A A-exploration A-late B B-late C C-meter checkpoint cycle-image stale-image",
            ),
        ],
        "goals::latch" => &[
            (
                "X22",
                "A A-started B B-removed C checkpoint migration model stale-image",
            ),
            ("X23", "A B B-memory C durability stale"),
        ],
        _ => return Err(Error::Mismatch),
    };

    let mut ids = BTreeSet::new();
    let mut required = BTreeSet::new();
    for &(id, variants) in plan {
        if !ids.insert(id) {
            return Err(Error::Duplicate);
        }
        for variant in variants.split(' ') {
            if !required.insert((id, variant)) {
                return Err(Error::Duplicate);
            }
        }
    }

    // 수집 전에 슬롯만 대조하고 관측열 검사는 verify에 맡긴다.
    let supplied: BTreeSet<_> = expected.iter().map(|&(slot, _)| slot).collect();
    if supplied.len() != expected.len() {
        return Err(Error::Duplicate);
    }
    if !supplied.is_subset(&required) {
        return Err(Error::Mismatch);
    }
    if supplied != required {
        return Err(Error::Missing);
    }

    verify(expected, collect)
}
