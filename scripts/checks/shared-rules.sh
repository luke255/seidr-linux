#!/usr/bin/env bash
# What Seiðr's devices share (crates/core/src/{connect,share,cast,listening,synced}): every Android test of it is here under
# its own name, and nothing that reads a stranger's words can panic on them.
# After Android's tests change: scripts/checks/shared-rules.sh <Android's source> says what's new there.
set -euo pipefail
cd "$(dirname "$0")/../.."
src=crates/core/src
bad=0
fail() { echo "$1" >&2; bad=1; }

# File here, Android's test class, and its tests: camelCase or in backticks there, snake_case here.
ported() {
    cat <<'EOF'
connect ConnectProtocolTest same_user_same_key_whatever_the_case other_user_or_password_differs account_key_is_pbkdf2_of_the_login login_id_is_cheap_and_distinct round_trips_a_large_queue a_stranger_cant_ask_for_much_memory a_guest_sends_little_until_trusted hello_states_its_version another_account_fails_on_the_first_frame ops_survive_the_trip volume_reads_the_same_to_older_and_newer_versions nobody_in_the_queue_isnt_the_same_as_no_joining a_sender_that_says_little_is_understood guest_handshake_agrees_on_key_and_code each_guest_connection_has_its_own_code signed_in_host_refuses_a_guest_and_signed_out_host_refuses_an_account asking_whos_listening_takes_an_accounts_devices_and_guests two_peoples_devices_talk_by_their_long_term_keys nobody_else_gets_into_a_shared_queue strangers_near_each_other_can_talk_and_share_a_salt someone_already_in_comes_back_over_bluetooth codes_come_only_from_the_exchanged_values
connect VolumeRulesTest ordinary_devices_keep_their_levels a_receiver_takes_one_step_however_far_is_asked a_receiver_that_reports_its_level_shows_it switching_outputs_is_not_the_receiver_reporting a_receiver_known_to_report_is_believed_after_a_restart an_hdmi_box_whose_level_is_ignored_steps_instead an_hdmi_box_that_takes_levels_keeps_them a_held_key_goes_at_the_receivers_pace the_latest_press_is_the_one_that_counts the_level_is_the_last_that_settled
cast CastTest wire_round_trips wire_matches_protobuf wire_skips_unknown_and_binary upcoming_stops_at_the_end_or_wraps plan_keeps_a_matching_preload plan_replaces_a_changed_tail plan_nothing_when_in_step plan_needs_the_current_item parses_media_status parses_receiver_status parses_queue_replies queue_load_starts_the_first_item_only
cast CastRelayTest routes_only_with_the_token ranges reads_the_request_head
share ShareRulesTest reads_back_what_it_writes ignores_what_it_cannot_follow a_long_queue_fits_in_a_comment rooms_are_found_until_they_go_quiet everyone_in_the_queue_gets_the_plays_once places_become_keys a_new_queue_starts_from_the_song_chosen adds_go_where_they_were_meant kids_take_turns a_grown_ups_song_keeps_its_place kids_have_limits an_advert_says_where_to_connect_and_nothing_else looks_for_any_host_or_just_one only_the_same_server_is_recognised
share OwnRulesTest alone_it_leads opening_another_device_shows_whats_playing of_two_playing_the_later_wins playing_beats_paused_whatever_the_times paused_long_ago_its_only_where_they_left_off every_device_comes_to_the_same_answer its_place_moves_on_only_while_playing reads_back_what_it_writes_and_only_this_persons a_long_queue_stays_reasonable people_go_with_the_music
listening ListeningRulesTest comment_round_trips only_the_exact_name_is_a_status_list playing_and_paused_show_stopped_and_expired_dont leaves_out_me other_apps_come_from_the_server_until_the_song_must_be_over a_status_list_covers_its_users_seidr_reports two_lists_from_one_user_both_count playing_comes_first_then_newest until_covers_the_rest_of_the_song_or_a_pause with_device_replaces_mine_and_drops_long_gone_ones a_card_each_unless_they_share_a_queue position_moves_only_while_playing what_someone_else_last_played_on_this_device_isnt_someone_listening
synced SyncedRulesTest each_settings_newest_wins_by_itself the_servers_wins_a_tie a_change_here_is_newer_than_what_it_replaces_whatever_the_clock_says taking_something_back_is_a_change_too nothing_changed_here_means_nothing_to_send a_devices_old_choices_give_way_to_the_servers names_this_device_doesnt_speak_for_are_left_alone reads_back_what_it_writes keeps_two_earlier_versions_and_not_one_for_every_tap a_damaged_version_falls_back_to_the_one_before a_newer_format_isnt_written_over a_profile_list_from_before_settings_has_a_picture knows_its_lists_by_name what_two_devices_played_is_put_together_play_by_play only_the_latest_plays_are_kept playing_something_doesnt_use_up_the_earlier_versions
EOF
}

# Android's test names, as they're spelled here.
named() {
    perl -0777 -ne 'while (/\@Test\b[^{=]*?\bfun\s+(?:`([^`]+)`|(\w+))/g) {
        my $n = $1 // $2;
        if (defined $1) { $n =~ s/\x27//g; $n =~ s/[^A-Za-z0-9]+/_/g } else { $n =~ s/([a-z0-9])([A-Z])/$1_$2/g; $n =~ s/([A-Z])([A-Z][a-z])/$1_$2/g }
        print lc($n), "\n" }' "$1"
}

while read -r here class names; do
    for name in $names; do
        grep -Pzoq "#\[test\]\nfn $name\(\)" "$src/$here/tests.rs" || fail "$src/$here/tests.rs: $class's $name isn't there"
    done
    if [[ $# -gt 0 ]]; then
        file=$(find "$1" -name "$class.kt" -path '*/test/*' | head -1)
        [[ -n $file ]] || { fail "$1 has no $class.kt"; continue; }
        diff <(tr ' ' '\n' <<<"$names" | sort) <(named "$file" | sort) >&2 || fail "$class: < is here, > is Android's"
    fi
done < <(ported)

# Clippy holds to the same (the deny at the top of each mod.rs); this sees that nobody has let something through.
for dir in connect share cast listening synced; do
    for lint in arithmetic_side_effects as_conversions expect_used indexing_slicing panic string_slice unreachable unwrap_used; do
        grep -q "clippy::$lint" "$src/$dir/mod.rs" || fail "$src/$dir/mod.rs: doesn't deny $lint"
    done
    for file in "$src/$dir"/*.rs; do
        case ${file##*/} in tests.rs | fuzz.rs | proof.rs) continue ;; esac
        # Up to the tests' own helpers at the end, without comments.
        found=$(sed '/^#\[cfg(test)\]$/,$d; s://.*$::' "$file" |
            grep -nP '\.unwrap\(\)|\.expect\(|\b(panic|unreachable|todo|unimplemented|assert|assert_eq)!|\bas (u|i|f)(8|16|32|64|128|size)\b|[\w)\]]\[(?!\]|\.\.\])|allow\(clippy::(arith|as_|exp|index|panic|string|unr|unw)|\bunsafe\b' || true)
        [[ -z $found ]] || fail "$file: $found"
    done
done
exit $bad
