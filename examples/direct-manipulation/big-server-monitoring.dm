# dm-title: the largest realistic sample: ORBITAL fleet telemetry (examples/dashboards/server-monitoring)
# dm-source: ../dashboards/server-monitoring/app.ptl
# dm-level: BIG
# dm-panel
# dm-size: 1440x900
# dm-frames: 5
#
# A study case kept as a sidecar: the program is the dashboard named by
# dm-source (18 hosts, KPI tiles, a streaming chart, a heatmap, an alert
# feed; `state`, `noise`, the clock), unchanged. The goals below were
# picked from its baseline draw list (DM_STUDY_DUMP=1); see the study doc
# for the auto-generated goals the harness also runs on it.
#
# rect#0 is the header bar, rect#3 the fleet card, rect#13/15/17/19 the
# four KPI tiles, rect#21 the streaming chart's card.
#
# dm-goal header-taller: rect#0.3 += 10 | expect=HEAD_H
# dm-goal fleet-wider: rect#3.2 += 20 | expect=fleet_w
# dm-goal kpi-taller: rect#13.3 += 16 | expect=tile_h
# dm-goal kpi-gap: rect#15.0 += 12, rect#13.0 += 0 | expect=S3,lit:2 xfail=the tiles split the row equally, so tile 2 moves with tile 1 fixed only if tile 1 widens: the cheapest edit is the gap count `3` in `(right_w - 3 * tile_gap) / 4` (3→0), a count no hint marks rigid
# dm-goal chart-down: rect#21.1 += 10
# dm-goal host-dot: circle#4.0 += 6
# dm-goal hero-dot: circle#1.2 += 2
