use image::{Rgb, RgbImage, imageops::{self, FilterType}};
use pccv1::panel::{self, Detection, PanelKind, PanelTracker, Transition};

fn screenshot() -> RgbImage {
    image::load_from_memory(include_bytes!("fixtures/panel-assist/backpack-header.png")).unwrap().into_rgb8()
}

#[test]
fn supplied_backpack_matches_at_multiple_sizes_and_brightness_levels() {
    let frame = screenshot();
    for width in [640, 960, 1278, 1920] {
        let resized = imageops::resize(&frame, width, frame.height() * width / frame.width(), FilterType::Triangle);
        assert!(panel::detect(&resized).backpack);
        for brightness in [-15, 0, 20] {
            assert!(panel::detect(&imageops::brighten(&resized, brightness)).backpack);
        }
    }
}

#[test]
fn blank_dark_and_unrelated_frames_do_not_match() {
    for (width, height) in [(960, 444), (1278, 590), (2336, 1080)] {
        for color in [Rgb([0, 0, 0]), Rgb([255, 255, 255]), Rgb([17, 45, 80])] {
            assert!(!panel::detect(&RgbImage::from_pixel(width, height, color)).backpack);
        }
    }
}

#[test]
fn tracker_confirms_open_close_and_requires_map_intent() {
    let backpack = Detection { close: Some([0.95, 0.057]), backpack: true };
    let map = Detection { close: Some([0.95, 0.057]), backpack: false };
    let mut tracker = PanelTracker::default();
    assert_eq!(tracker.observe(backpack, 0.), None);
    assert_eq!(tracker.observe(Detection::default(), 0.1), None);
    assert_eq!(tracker.observe(backpack, 0.2), None);
    assert_eq!(tracker.observe(backpack, 0.3), Some(Transition::Open(PanelKind::Backpack)));
    assert_eq!(tracker.observe(Detection::default(), 0.4), None);
    assert_eq!(tracker.observe(Detection::default(), 0.5), None);
    assert_eq!(tracker.observe(Detection::default(), 0.6), Some(Transition::Closed));
    assert_eq!(tracker.observe(map, 0.7), None);
    assert_eq!(tracker.observe(map, 0.8), None);
    tracker.request_map(0.9);
    assert_eq!(tracker.observe(map, 1.0), Some(Transition::Open(PanelKind::Map)));
}

#[test]
fn header_sampling_matches_full_frame_with_video_coordinates() {
    let source = screenshot();
    for width in [640, 960, 1278, 2336] {
        let frame = imageops::resize(&source, width, source.height() * width / source.width(), FilterType::Triangle);
        let height = panel::header_height(frame.width(), frame.height());
        assert!(height < frame.height() / 3);
        let header = imageops::crop_imm(&frame, 0, 0, frame.width(), height).to_image();
        let header_detection = panel::detect_header(&header, frame.height());
        let full_detection = panel::detect(&frame);
        assert_eq!(header_detection.backpack, full_detection.backpack);
        assert_eq!(header_detection.close, full_detection.close);
    }
}
