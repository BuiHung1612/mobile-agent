mod support;
use support::TestEnv;

#[test]
fn pixel_taps_use_the_last_screenshot_while_point_taps_keep_their_units() {
    let env = TestEnv::start("android");
    let missing = env
        .cli(&["--json", "tap", "--pixels", "223.5,500"])
        .failed()
        .json();
    assert_eq!(missing["code"], "invalid_argument");
    env.cli(&["screenshot", "shot.jpg"]).ok();
    let tapped = env
        .cli(&["--json", "tap", "--pixels", "223.5,500"])
        .ok()
        .json();
    assert_eq!(tapped["data"]["x"], 204.0);
    assert_eq!(tapped["data"]["y"], 456.0);
    let points = env.cli(&["--json", "tap", "--points", "10,20"]).ok().json();
    assert_eq!(points["data"]["x"], 10.0);
    assert_eq!(points["data"]["y"], 20.0);
    assert_eq!(
        env.cli(&["--json", "tap", "--points", "NaN,2"])
            .failed()
            .json()["code"],
        "invalid_argument"
    );
}
