use super::parser::parse_svg;
use super::*;

#[test]
fn style_builder_is_chainable() {
    let style = IconStyle::new(Color32::WHITE).stroke(1.25);
    assert_eq!(style.stroke_width, 1.25);
    assert_eq!(style.color, Color32::WHITE);
}

#[test]
fn icon_table_matches_enum_indices() {
    assert_eq!(Icon::ALL.len(), 43);
    for (index, icon) in Icon::ALL.iter().enumerate() {
        assert_eq!(*icon as usize, index, "{} is out of order", icon.name());
    }
}

#[test]
fn every_svg_asset_parses_and_has_geometry() {
    for icon in Icon::ALL {
        let source = icon.source();
        assert!(
            source.contains("<svg") && source.contains("</svg>"),
            "{} is not an SVG document",
            icon.name()
        );
        assert!(
            source.contains("currentColor"),
            "{} must be themeable",
            icon.name()
        );
        let geometry = parse_svg(source)
            .unwrap_or_else(|error| panic!("{} failed to parse: {error}", icon.name()));
        let has_shapes = !geometry.paths.is_empty()
            || !geometry.circles.is_empty()
            || !geometry.rects.is_empty();
        assert!(has_shapes, "{} parsed to no geometry", icon.name());
        for path in &geometry.paths {
            assert!(
                path.points.len() >= 2,
                "{} has a degenerate path",
                icon.name()
            );
            for &(x, y) in &path.points {
                assert!(
                    x.is_finite() && y.is_finite(),
                    "{} produced a non-finite point",
                    icon.name()
                );
                assert!(
                    (-40.0..=64.0).contains(&x) && (-40.0..=64.0).contains(&y),
                    "{} produced an out-of-range point ({x}, {y})",
                    icon.name()
                );
            }
        }
    }
}

#[test]
fn svg_parser_supports_shapes_and_path_commands() {
    let svg = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor">
            <path d="M2 12h20M12 2v20M4 18l4-4c1-1 2-1 3 0s2 1 3 0q2-2 4 0t4 0a4 4 0 0 1-4 4z"/>
            <circle cx="12" cy="8" r="1" fill="currentColor" stroke="none"/>
            <circle cx="19" cy="5" r="2"/>
            <rect x="3" y="4" width="8" height="6" rx="2"/>
            <line x1="1" y1="1" x2="2" y2="2"/>
            <polyline points="1,2 3,4 5,6"/>
            <polygon points="6,7 8,9 10,11"/>
        </svg>"#;
    let geometry = parse_svg(svg).unwrap();
    assert_eq!(geometry.circles.len(), 2);
    assert!(geometry.circles[0].filled);
    assert!(!geometry.circles[1].filled);
    assert_eq!(geometry.rects.len(), 1);
    assert_eq!(geometry.rects[0].rx, 2.0);
    assert!(geometry.paths.len() >= 5);
    // Arcs are sampled into many points and closed paths are marked.
    let arc_path = geometry
        .paths
        .iter()
        .find(|path| path.closed)
        .expect("closed path");
    assert!(arc_path.points.len() > 8);
    let polygon = geometry
        .paths
        .iter()
        .find(|path| path.points.len() == 3 && path.closed)
        .expect("polygon");
    assert_eq!(polygon.points[0], (6.0, 7.0));
}

#[test]
fn relative_commands_and_arcs_stay_inside_the_viewbox() {
    let svg = r#"<svg><path d="m12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z"/></svg>"#;
    let geometry = parse_svg(svg).unwrap();
    let path = &geometry.paths[0];
    assert!(path.closed);
    assert!(path.points.len() >= 12);
    for &(x, y) in &path.points {
        assert!((1.0..=23.0).contains(&x), "x={x}");
        assert!((1.0..=23.0).contains(&y), "y={y}");
    }
}
