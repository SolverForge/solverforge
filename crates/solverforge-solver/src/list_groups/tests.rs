//! Group index and joint placement coverage.

use super::*;

fn placements(member_count: usize, list_len: usize, gap: Option<usize>) -> Vec<Vec<usize>> {
    let mut all = Vec::new();
    let mut placements = JointPlacements::new(member_count, list_len, gap);
    while let Some(positions) = placements.next() {
        all.push(positions.to_vec());
    }
    all
}

#[test]
fn unbounded_pairs_cover_every_increasing_position_pair() {
    let all = placements(2, 3, None);
    assert_eq!(all.len(), 10);
    assert_eq!(all.first(), Some(&vec![0, 1]));
    assert_eq!(all.last(), Some(&vec![3, 4]));
    assert!(all.iter().all(|pair| pair[0] < pair[1] && pair[1] <= 4));
}

#[test]
fn member_gap_bounds_the_elements_between_members() {
    assert_eq!(
        placements(2, 3, Some(0)),
        vec![vec![0, 1], vec![1, 2], vec![2, 3], vec![3, 4]]
    );
    assert_eq!(placements(2, 3, Some(1)).len(), 7);
    let triples = placements(3, 2, Some(1));
    assert!(triples
        .iter()
        .all(|triple| triple[1] - triple[0] <= 2 && triple[2] - triple[1] <= 2));
    assert_eq!(triples.len(), 8);
}

#[test]
fn a_single_member_tries_every_position() {
    assert_eq!(placements(1, 2, Some(0)), vec![vec![0], vec![1], vec![2]]);
}

fn route_score(entity: usize, positions: &[usize]) -> i64 {
    // Owner 2 is best, and members far apart score better.
    let spread = positions.last().unwrap() - positions[0];
    (entity as i64) * 100 + spread as i64 - positions[0] as i64
}

#[test]
fn search_finds_the_best_placement_and_the_runner_up() {
    let JointSearch::Done { best, second } = search_joint_placement(
        &[0, 1, 2],
        2,
        |_| 3,
        JointBounds::default(),
        |entity, positions| Some(route_score(entity, positions)),
    ) else {
        panic!("search was not interrupted");
    };
    let best = best.expect("a placement exists");
    assert_eq!((best.entity, best.positions.to_vec()), (2, vec![0, 4]));
    assert_eq!(best.score, 204);
    assert_eq!(second, Some(203));
}

#[test]
fn the_owner_shortlist_searches_only_the_best_contiguous_owners() {
    let mut evaluated = Vec::new();
    let bounds = JointBounds::from_config(None, std::num::NonZeroU8::new(1));
    let JointSearch::Done { best, .. } = search_joint_placement(
        &[0, 1, 2],
        2,
        |_| 3,
        bounds,
        |entity, positions| {
            evaluated.push((entity, positions.to_vec()));
            Some(route_score(entity, positions))
        },
    ) else {
        panic!("search was not interrupted");
    };
    assert_eq!(best.expect("a placement exists").entity, 2);
    // Four contiguous placements per owner, then owner 2's six others.
    assert_eq!(evaluated.len(), 3 * 4 + 6);
    assert!(evaluated[12..].iter().all(|(entity, _)| *entity == 2));
}

#[test]
fn search_stops_when_eval_does() {
    let mut calls = 0;
    let outcome = search_joint_placement(
        &[0],
        2,
        |_| 3,
        JointBounds::default(),
        |_, _| {
            calls += 1;
            (calls < 3).then_some(0)
        },
    );
    assert_eq!(outcome, JointSearch::<i64>::Interrupted);
    assert_eq!(calls, 3);
}

fn pairs(element: &usize, members: &mut Vec<usize>) {
    // Elements 0..4 pair up as (0, 1) and (2, 3); 4 is alone.
    if *element < 4 {
        let first = element - element % 2;
        members.extend([first, first + 1]);
    }
}

#[test]
fn group_hooks_borrow_frozen_elements_and_return_owned_members() {
    struct Element(usize);
    let source = [Element(0), Element(1)];
    let groups = ListElementGroups::from_hook(
        source.len(),
        |index| source.get(index),
        |element: &Element| element.0,
        |element, members| {
            assert!(std::ptr::eq(element, &source[element.0]));
            members.extend([Element(1), Element(0)]);
        },
    );
    assert_eq!(groups.members(0), &[1, 0]);
}

#[test]
fn the_index_keeps_multi_member_groups_in_declared_order() {
    let groups = ListElementGroups::from_hook(5, Some, |element| *element, pairs);
    assert_eq!(groups.group_count(), 2);
    assert_eq!(groups.members(0), &[0, 1]);
    assert_eq!(groups.members(1), &[2, 3]);
    assert_eq!(groups.group_of_key(3), Some(1));
    assert_eq!(groups.group_of_key(4), None);

    let routes = [vec![0, 4, 1], vec![2], vec![]];
    let placement = ListGroupPlacement::locate(
        &groups,
        routes.len(),
        |entity| routes[entity].len(),
        |entity, position| routes[entity].get(position).copied(),
    );
    assert_eq!(placement.member_position(&groups, 0, 1), Some((0, 2)));
    assert!(placement.group_is_assigned(&groups, 0));
    assert!(!placement.group_is_assigned(&groups, 1));
}

#[test]
fn assigned_groups_skip_missing_members_without_shifting_later_ranges() {
    let groups = ListElementGroups::from_hook(
        9,
        Some,
        |element: &usize| *element,
        |element, members| {
            let start = element - element % 3;
            members.extend([start + 2, start, start + 1]);
        },
    );
    let routes = [[6, 1, 5, 0], [8, 4, 7, 2]];
    let placement = ListGroupPlacement::locate(
        &groups,
        routes.len(),
        |entity| routes[entity].len(),
        |entity, position| Some(routes[entity][position]),
    );
    let assigned = placement
        .map_assigned(&groups, &mut (), |members, _| Some(members))
        .unwrap();
    assert_eq!(assigned.len(), 2);
    assert_eq!(assigned[0].as_slice(), &[(1, 3), (0, 3), (0, 1)]);
    assert_eq!(assigned[1].as_slice(), &[(1, 0), (0, 0), (1, 2)]);
}

#[test]
fn assigned_groups_discard_partial_results_on_interruption() {
    struct StopAtFourthMember(usize);
    impl crate::stats::choice::Observe for StopAtFourthMember {
        fn stopped(&mut self) -> bool {
            self.0 += 1;
            self.0 == 4
        }
    }

    let groups = ListElementGroups::from_hook(4, Some, |element| *element, pairs);
    let placement = ListGroupPlacement::locate(&groups, 1, |_| 4, |_, position| Some(position));
    let mut mapped = 0;
    let result = placement.map_assigned(&groups, &mut StopAtFourthMember(0), |members, _| {
        mapped += 1;
        Some(members)
    });
    assert_eq!(mapped, 1);
    assert!(result.is_none());
}

#[test]
#[should_panic(expected = "another member declared")]
fn members_that_disagree_about_their_group_are_rejected() {
    ListElementGroups::from_hook(
        3,
        Some,
        |element| *element,
        |element: &usize, members: &mut Vec<usize>| match element {
            0 => members.extend([0, 1]),
            1 => members.extend([1, 2]),
            _ => {}
        },
    );
}

#[test]
fn a_spilled_joint_winner_keeps_the_best_coordinates_and_runner_up() {
    let mut scored = 0;
    let result = search_joint_placement(
        &[0, 1],
        8,
        |_| 2,
        JointBounds::default(),
        |_, _| {
            scored += 1;
            Some(scored)
        },
    );
    let JointSearch::Done {
        best: Some(best),
        second,
    } = result
    else {
        panic!("expected a completed joint placement");
    };
    assert_eq!(best.entity, 1);
    assert_eq!(best.positions.as_slice(), &[2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(best.score, scored);
    assert_eq!(second, Some(scored - 1));
}

#[test]
fn full_inline_shortlist_never_spills_on_replacement() {
    let mut ranked = smallvec::SmallVec::new();
    for rank in 0..1024 {
        joint::retain_owner(&mut ranked, 16, rank, rank);
        assert!(!ranked.spilled());
        assert_eq!(ranked.len(), (rank + 1).min(16));
        assert_eq!(ranked[0], (rank, rank));
    }
}

#[test]
fn shortlisted_owners_match_full_ranking_with_ties_and_exclusions() {
    let owners: Vec<_> = (0..100).rev().collect();
    for limit in [1, 4, 16, 17, 64, 99] {
        let mut visited = Vec::new();
        let result = search_eligible_placement(
            &owners,
            2,
            |_| 1,
            JointBounds::from_config(None, std::num::NonZeroU8::new(limit)),
            None,
            |owner, pos, _| {
                if pos == [0, 2] {
                    visited.push(owner);
                }
                if owner % 7 == 0 {
                    Placement::Excluded
                } else {
                    Placement::Scored(owner % 11)
                }
            },
        );
        assert!(matches!(result, JointSearch::Done { .. }));
        let mut ranked: Vec<_> = owners.iter().copied().filter(|v| v % 7 != 0).collect();
        ranked.sort_by_key(|owner| std::cmp::Reverse(owner % 11));
        ranked.truncate(usize::from(limit));
        ranked.sort_unstable_by_key(|owner| std::cmp::Reverse(*owner));
        assert_eq!(visited, ranked);
    }
}

#[test]
fn a_split_pair_probe_can_rank_an_owner_but_never_win_or_set_regret() {
    let result = search_eligible_placement(
        &[0, 1],
        2,
        |_| 2,
        JointBounds::from_config(None, std::num::NonZeroU8::new(1)),
        None,
        |owner, pos, ranking| {
            assert_eq!(ranking, JointPlacements::is_contiguous(pos));
            match (owner, pos) {
                (0, [1, 2]) => Placement::RankOnly(100),
                (0, [0, 3]) => Placement::Scored(9),
                (1, _) => Placement::Scored(5),
                _ => Placement::Scored(1),
            }
        },
    );
    let JointSearch::Done {
        best: Some(best),
        second,
    } = result
    else {
        panic!()
    };
    assert_eq!((best.entity, best.score, second), (0, 9, Some(5)));
    assert_eq!(best.positions.as_slice(), &[0, 3]);
}

#[test]
fn excluded_placements_neither_stop_nor_enter_regret() {
    for shortlist in [None, std::num::NonZeroU8::new(1)] {
        let result = search_eligible_placement(
            &[0, 1],
            2,
            |_| 2,
            JointBounds::from_config(None, shortlist),
            None,
            |owner, pos, _| match (owner, pos) {
                (1, [1, 2]) => Placement::Scored(3),
                (1, [0, 3]) => Placement::Scored(7),
                _ => Placement::Excluded,
            },
        );
        let JointSearch::Done {
            best: Some(best),
            second,
        } = result
        else {
            panic!()
        };
        assert_eq!((best.entity, best.score, second), (1, 7, Some(3)));
        assert_eq!(best.positions.as_slice(), &[0, 3]);
    }
}

#[test]
fn contiguous_winner_keeps_the_scored_buffer_after_later_probes() {
    use std::num::NonZeroU8;

    let mut winning = None;
    let result = search_eligible_placement(
        &[0, 1],
        8,
        |_| 2,
        JointBounds::from_config(NonZeroU8::new(1), NonZeroU8::new(1)),
        None,
        |owner, positions, ranking| {
            assert!(ranking);
            if owner == 0 && positions[0] == 1 {
                winning = Some(positions.as_ptr());
                Placement::Scored(10)
            } else {
                Placement::Scored(positions[0])
            }
        },
    );
    let JointSearch::Done {
        best: Some(best),
        second,
    } = result
    else {
        panic!()
    };
    assert_eq!(second, Some(2));
    assert_eq!(best.entity, 0);
    assert_eq!(best.positions.as_slice(), &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(Some(best.positions.as_ptr()), winning);
}

#[test]
fn lexicographic_improvements_transfer_the_scored_buffer_without_skipping_successors() {
    let expected = placements(6, 3, None);
    let mut seen = 0;
    let mut winning = None;
    let JointSearch::Done {
        best: Some(best),
        second,
    } = search_joint_placement(
        &[0],
        6,
        |_| 3,
        JointBounds::default(),
        |_, positions| {
            assert_eq!(positions, expected[seen]);
            seen += 1;
            if seen == 41 {
                winning = Some(positions.as_ptr());
            }
            Some(41usize.saturating_sub(seen.abs_diff(41)))
        },
    )
    else {
        panic!()
    };
    assert_eq!(seen, 84);
    assert_eq!(best.positions.as_slice(), expected[40]);
    assert_eq!(Some(best.positions.as_ptr()), winning);
    assert_eq!(second, Some(40));
}

#[test]
fn sampled_gaps_score_actual_coordinates_and_retain_the_runner_up() {
    let mut seen = Vec::new();
    let result = search_eligible_placement(
        &[3],
        1,
        |_| 201,
        JointBounds::default(),
        Some(5),
        |owner, pos, _| {
            assert_eq!(owner, 3);
            seen.push(pos[0]);
            Placement::Scored(pos[0])
        },
    );
    assert_eq!(seen, [0, 50, 100, 150, 201]);
    let JointSearch::Done {
        best: Some(choice),
        second,
    } = result
    else {
        panic!()
    };
    assert_eq!(choice.positions.as_slice(), &[201]);
    assert_eq!(second, Some(150));
}

#[test]
fn contiguous_only_shortlist_never_reopens_a_ranked_owner() {
    let mut reads = [0; 3];
    let mut attempts = 0;
    let one = std::num::NonZeroU8::new(1);
    let result = search_eligible_placement(
        &[0, 1, 2],
        3,
        |owner| {
            reads[owner] += 1;
            4
        },
        JointBounds::from_config(one, one),
        None,
        |owner, positions, ranking| {
            assert!(ranking);
            attempts += 1;
            if owner == 1 {
                Placement::RankOnly(99)
            } else {
                Placement::Scored(10 * owner + positions[0])
            }
        },
    );
    let JointSearch::Done {
        best: Some(choice),
        second,
    } = result
    else {
        panic!()
    };
    assert_eq!(reads, [1; 3]);
    assert_eq!(attempts, 15);
    assert_eq!((choice.entity, choice.score, second), (2, 24, Some(23)));
    assert_eq!(choice.positions.as_slice(), &[4, 5, 6]);
}
