use super::*;

#[test]
fn clip_and_unknown_tags_decode() {
    let mut env = Env::new();
    register_draw(&mut env);
    env.register_native(
        "host_marker",
        |state| {
            emit_draw(state, "marker", vec![Value::Int(7)]);
            state.push_nil();
            Ok(1)
        },
        DRAW,
    );
    env.run_source(&crate::script_for(&env, "native fn host_marker()\nclip(1, 2, 30, 40)\nhost_marker()\nclip_none()"))
        .expect("run_source");
    let cmds = take_draw_commands(&mut env);
    assert_eq!(cmds.len(), 3);
    assert_eq!(
        cmds[0],
        DrawCommand::Clip {
            x: 1,
            y: 2,
            w: 30,
            h: 40,
            radius: 0
        }
    );
    match &cmds[1] {
        DrawCommand::Host { tag, data } => {
            assert_eq!(tag, "marker");
            assert_eq!(data, &vec![Value::Int(7)]);
        }
        other => panic!("expected Host command, got {other:?}"),
    }
    assert_eq!(cmds[2], DrawCommand::ClipNone);
}

#[test]
fn image_source_geometry_and_alpha_decode() {
    let mut env = Env::new();
    register_draw(&mut env);
    env.run_source(
        &crate::script_for(&env, "draw_image(\"assets/gauge.png\", 1, 2, 30, 40)\n\
         draw_image(\"assets/glow.png\", 5, 6, 70, 80, 128)"),
    )
    .expect("run");
    assert_eq!(
        take_draw_commands(&mut env),
        vec![
            DrawCommand::Image {
                source: "assets/gauge.png".into(),
                x: 1,
                y: 2,
                w: 30,
                h: 40,
                a: 255,
                radius: 0,
                tint: None,
                src: None,
                slice: None,
            },
            DrawCommand::Image {
                source: "assets/glow.png".into(),
                x: 5,
                y: 6,
                w: 70,
                h: 80,
                a: 128,
                radius: 0,
                tint: None,
                src: None,
                slice: None,
            },
        ]
    );
}

#[test]
fn rect_alpha_and_radius_decode() {
    let mut env = Env::new();
    register_draw(&mut env);
    // Opaque short form: no alpha, square corners.
    env.run_source(&crate::script_for(&env, "draw_rect(0, 0, 10, 10, 1, 2, 3)"))
        .expect("run");
    // Translucent long form.
    env.run_source(&crate::script_for(&env, "draw_rect(0, 0, 10, 10, 1, 2, 3, 128)"))
        .expect("run");
    // Rounded via the convenience native (radius 6, alpha 200).
    env.run_source(&crate::script_for(&env, "draw_rect_rounded(0, 0, 10, 10, 6, 1, 2, 3, 200)"))
        .expect("run");
    let cmds = take_draw_commands(&mut env);
    assert_eq!(
        cmds[0],
        DrawCommand::Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            r: 1,
            g: 2,
            b: 3,
            a: 255,
            radius: 0
        }
    );
    assert_eq!(
        cmds[1],
        DrawCommand::Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            r: 1,
            g: 2,
            b: 3,
            a: 128,
            radius: 0
        }
    );
    assert_eq!(
        cmds[2],
        DrawCommand::Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            r: 1,
            g: 2,
            b: 3,
            a: 200,
            radius: 6
        }
    );
}

#[test]
fn polyline_decodes_points_alpha_and_width() {
    let mut env = Env::new();
    register_draw(&mut env);
    env.run_source(&crate::script_for(&env, "draw_polyline([[0, 0], [10, 5], [20, 0]], 1, 2, 3, 128, 6)"))
        .expect("run");
    assert_eq!(
        take_draw_commands(&mut env),
        vec![DrawCommand::Polyline {
            points: vec![(0, 0), (10, 5), (20, 0)],
            r: 1,
            g: 2,
            b: 3,
            a: 128,
            width: 6,
        }]
    );
    // Short form: opaque hairline, the same defaults draw_line has.
    env.run_source(&crate::script_for(&env, "draw_polyline([[0, 0], [1, 1]], 4, 5, 6)"))
        .expect("run");
    assert!(matches!(
        take_draw_commands(&mut env)[0],
        DrawCommand::Polyline {
            a: 255,
            width: 1,
            ..
        }
    ));
}

#[test]
fn ellipse_circle_outline_and_arc_decode() {
    let mut env = Env::new();
    register_draw(&mut env);
    env.run_source(
        &crate::script_for(&env, "draw_ellipse(50, 40, 30, 10, 200, 100, 50)\n\
         draw_ellipse_outline(50, 40, 30, 10, 200, 100, 50, 128, 4)\n\
         draw_circle_outline(8, 9, 7, 1, 2, 3)\n\
         fill_arc(60, 60, 20.0, 40.0, 0.0, 1.5, 9, 8, 7, 200)"),
    )
    .expect("run");
    let cmds = take_draw_commands(&mut env);
    assert_eq!(
        cmds[0],
        DrawCommand::Ellipse {
            cx: 50,
            cy: 40,
            rx: 30,
            ry: 10,
            r: 200,
            g: 100,
            b: 50,
            a: 255,
        }
    );
    assert_eq!(
        cmds[1],
        DrawCommand::EllipseOutline {
            cx: 50,
            cy: 40,
            rx: 30,
            ry: 10,
            r: 200,
            g: 100,
            b: 50,
            a: 128,
            width: 4,
        }
    );
    // A circle outline is the rx == ry case of the same command.
    assert_eq!(
        cmds[2],
        DrawCommand::EllipseOutline {
            cx: 8,
            cy: 9,
            rx: 7,
            ry: 7,
            r: 1,
            g: 2,
            b: 3,
            a: 255,
            width: 1,
        }
    );
    assert_eq!(
        cmds[3],
        DrawCommand::Arc {
            cx: 60,
            cy: 60,
            r_in: 20.0,
            r_out: 40.0,
            a0: 0.0,
            a1: 1.5,
            r: 9,
            g: 8,
            b: 7,
            a: 200,
        }
    );
}

#[test]
fn arc_angles_keep_their_fraction() {
    // Ints are accepted, but a fractional sweep must survive as a float —
    // truncating it would quantize every pie chart to whole radians.
    let mut env = Env::new();
    register_draw(&mut env);
    env.run_source(&crate::script_for(&env, "fill_arc(0, 0, 0, 10, 0.25, 2.75, 1, 2, 3)"))
        .expect("run");
    match take_draw_commands(&mut env)[0] {
        DrawCommand::Arc { a0, a1, r_in, .. } => {
            assert!((a0 - 0.25).abs() < 1e-6, "a0 was {a0}");
            assert!((a1 - 2.75).abs() < 1e-6, "a1 was {a1}");
            assert_eq!(r_in, 0.0, "an int radius still decodes");
        }
        ref other => panic!("expected an arc, got {other:?}"),
    }
}

#[test]
fn rounded_outline_carries_radius_and_plain_outline_does_not() {
    let mut env = Env::new();
    register_draw(&mut env);
    env.run_source(
        &crate::script_for(&env, "draw_rect_outline(0, 0, 10, 10, 1, 2, 3, 128, 2)\n\
         draw_rect_rounded_outline(0, 0, 10, 10, 4, 1, 2, 3, 128, 2)"),
    )
    .expect("run");
    let cmds = take_draw_commands(&mut env);
    assert!(matches!(
        cmds[0],
        DrawCommand::RectOutline {
            a: 128,
            width: 2,
            radius: 0,
            ..
        }
    ));
    assert!(matches!(
        cmds[1],
        DrawCommand::RectOutline {
            a: 128,
            width: 2,
            radius: 4,
            ..
        }
    ));
    // The square outline must still serialize to its pre-radius JSON.
    let json = serde_json::to_string(&cmds[0]).unwrap();
    assert!(!json.contains("radius"), "{json}");
}

#[test]
fn concave_fill_and_fan_decode() {
    let mut env = Env::new();
    register_draw(&mut env);
    env.run_source(
        &crate::script_for(&env, "fill_polygon([[0, 0], [10, 10], [20, 0], [10, 30]], 1, 2, 3, 90)\n\
         fill_fan(5, 5, [[0, 0], [10, 0], [10, 10]], 4, 5, 6)"),
    )
    .expect("run");
    let cmds = take_draw_commands(&mut env);
    assert_eq!(
        cmds[0],
        DrawCommand::Polygon {
            points: vec![(0, 0), (10, 10), (20, 0), (10, 30)],
            r: 1,
            g: 2,
            b: 3,
            a: 90,
        }
    );
    assert_eq!(
        cmds[1],
        DrawCommand::Fan {
            cx: 5,
            cy: 5,
            points: vec![(0, 0), (10, 0), (10, 10)],
            r: 4,
            g: 5,
            b: 6,
            a: 255,
        }
    );
}

#[test]
fn point_lists_are_validated_at_the_call_site() {
    let mut env = Env::new();
    register_draw(&mut env);
    // A non-list, a too-short list, and a malformed point each fail at the
    // call rather than being silently dropped when the host decodes.
    assert!(env.run_source(&crate::script_for(&env, "fill_polygon(7, 1, 2, 3)")).is_err());
    assert!(
        env.run_source(&crate::script_for(&env, "fill_polygon([[0, 0], [1, 1]], 1, 2, 3)"))
            .is_err()
    );
    assert!(
        env.run_source(&crate::script_for(&env, "draw_polyline([[0, 0, 0]], 1, 2, 3)"))
            .is_err()
    );
    // vec2 points are the other accepted spelling.
    // `import vec2` goes ahead of whatever `script_for` leads with.
    let script = crate::script_for(&env, "draw_polyline([vec2(1, 2), vec2(3, 4)], 1, 2, 3)");
    env.run_source(&format!("import vec2; {script}"))
        .expect("vec2 points");
    assert_eq!(
        take_draw_commands(&mut env),
        vec![DrawCommand::Polyline {
            points: vec![(1, 2), (3, 4)],
            r: 1,
            g: 2,
            b: 3,
            a: 255,
            width: 1,
        }]
    );
}

#[test]
fn opaque_defaults_are_not_serialized() {
    // An opaque, square, hairline primitive must serialize to the exact
    // pre-alpha JSON shape (no `a`/`radius`/`width`) so existing consumers
    // and the protocol docs stay valid.
    let cmd = DrawCommand::Rect {
        x: 1,
        y: 2,
        w: 3,
        h: 4,
        r: 5,
        g: 6,
        b: 7,
        a: 255,
        radius: 0,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(
        json,
        r#"{"op":"rect","x":1,"y":2,"w":3,"h":4,"r":5,"g":6,"b":7}"#
    );
    // But a translucent rounded rect includes the extra fields.
    let cmd = DrawCommand::Rect {
        x: 1,
        y: 2,
        w: 3,
        h: 4,
        r: 5,
        g: 6,
        b: 7,
        a: 128,
        radius: 8,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(
        json.contains(r#""a":128"#) && json.contains(r#""radius":8"#),
        "{json}"
    );
}
