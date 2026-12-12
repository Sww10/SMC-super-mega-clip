//! The microphone picker's model. Listing real devices is Windows-only (WASAPI) and lives in
//! `smc-win`; everything about *choosing* is here so it is testable.

use smc_core::config::MicDevice;

pub const LABEL_DEFAULT: &str = "System default";
pub const LABEL_OFF: &str = "Off (no microphone)";
pub const LABEL_MISSING: &str = "Unavailable microphone";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicInfo {
    pub id: String,
    pub name: String,
}

/// Where microphones come from (WASAPI on Windows, a fake in tests).
pub trait MicSource {
    fn list(&self) -> Vec<MicInfo>;
}

/// What the dropdown shows: Default, then each device (duplicate names get " (2)", " (3)"), then Off.
pub fn labels(devices: &[MicInfo]) -> Vec<String> {
    let mut out = vec![LABEL_DEFAULT.to_string()];
    for d in devices {
        let mut label = d.name.clone();
        let mut n = 2;
        while out.contains(&label) {
            label = format!("{} ({n})", d.name);
            n += 1;
        }
        out.push(label);
    }
    out.push(LABEL_OFF.to_string());
    out
}

/// Which choice does the picked label mean? `None` for a label that no longer exists.
pub fn choice_for_label(label: &str, devices: &[MicInfo]) -> Option<MicDevice> {
    match label {
        LABEL_DEFAULT => Some(MicDevice::Default),
        LABEL_OFF => Some(MicDevice::Off),
        _ => {
            let l = labels(devices);
            let i = l.iter().position(|x| x == label)?;
            // labels() = [default, devices..., off]
            devices.get(i.checked_sub(1)?).map(|d| MicDevice::Endpoint(d.id.clone()))
        }
    }
}

/// The label to show for the saved choice ("Unavailable microphone" if it was unplugged).
pub fn label_for_choice(choice: &MicDevice, devices: &[MicInfo]) -> String {
    match choice {
        MicDevice::Default => LABEL_DEFAULT.into(),
        MicDevice::Off => LABEL_OFF.into(),
        MicDevice::Endpoint(id) => match devices.iter().position(|d| &d.id == id) {
            Some(i) => labels(devices)[i + 1].clone(),
            None => LABEL_MISSING.into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, name: &str) -> MicInfo {
        MicInfo { id: id.into(), name: name.into() }
    }

    #[test]
    fn labels_are_unique_and_ordered() {
        let devs = [d("a", "Mic"), d("b", "Mic"), d("c", "USB Headset")];
        assert_eq!(labels(&devs), vec![LABEL_DEFAULT, "Mic", "Mic (2)", "USB Headset", LABEL_OFF]);
    }

    #[test]
    fn picking_maps_back_to_the_right_device() {
        let devs = [d("a", "Mic"), d("b", "Mic"), d("c", "USB Headset")];
        assert_eq!(choice_for_label("Mic (2)", &devs), Some(MicDevice::Endpoint("b".into())));
        assert_eq!(choice_for_label("USB Headset", &devs), Some(MicDevice::Endpoint("c".into())));
        assert_eq!(choice_for_label(LABEL_OFF, &devs), Some(MicDevice::Off));
        assert_eq!(choice_for_label(LABEL_DEFAULT, &devs), Some(MicDevice::Default));
        assert_eq!(choice_for_label("Gone", &devs), None);
    }

    #[test]
    fn saved_choice_shows_the_right_label() {
        let devs = [d("a", "Mic"), d("b", "Mic")];
        assert_eq!(label_for_choice(&MicDevice::Endpoint("b".into()), &devs), "Mic (2)");
        assert_eq!(label_for_choice(&MicDevice::Endpoint("zzz".into()), &devs), LABEL_MISSING);
        assert_eq!(label_for_choice(&MicDevice::Default, &[]), LABEL_DEFAULT);
    }

    #[test]
    fn a_device_named_like_a_fixed_label_does_not_break_mapping() {
        let devs = [d("a", "System default")];
        assert_eq!(labels(&devs)[1], "System default (2)");
        assert_eq!(choice_for_label("System default (2)", &devs), Some(MicDevice::Endpoint("a".into())));
        assert_eq!(choice_for_label("System default", &devs), Some(MicDevice::Default));
    }
}
