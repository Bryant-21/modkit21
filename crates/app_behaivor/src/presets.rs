use serde_json::{Value, json};

pub fn weapon_toggle_variables() -> Vec<Value> {
    let var = |name: &str, value: &str, max: &str| {
        json!({"variableName": name, "variableType": 4, "variableValue": value, "variableMinValue": "0", "variableMaxValue": max})
    };
    vec![
        var("fToggleBlend", "0", "1"),
        var("fToggleBlendDampened", "0", "1"),
        var("fDampRate", "0.949999988079071", "0.99000000953674316"),
        var("fCoolTimer", "0", "0"),
    ]
}

pub const WEAPON_TOGGLE_EVENTS: [&str; 7] = ["SoundPlay", "SoundStop", "WeaponFire", "attackStartAuto", "attackStateExit", "CoolDown00", "end"];

pub fn standard_transitions() -> Vec<Value> {
    let transition = |name: &str, duration: &str| {
        json!({"transitionName": name, "transitionDuration": duration,
            "transitionSelfTransitionMode": 0, "transitionEventMode": 0,
            "transitionFlags": 0, "transitionEndMode": 0,
            "transitionBlendCurve": 0, "transitionVariableBindingSet": 0,
            "transitionToGeneratorStartTimeFraction": "0"})
    };
    vec![transition("zeroDuration", "0"), transition("halfSecondBlend", "0.5")]
}
