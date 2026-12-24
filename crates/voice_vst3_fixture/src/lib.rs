//! Test-only VST3 plugin (after `vst3` examples/gain.rs): output = input * gain * mode, delayed by
//! `LATENCY` samples and reported as latency. Parameters: 0 "Gain" (plain 0..2, default 1),
//! 1 "Mode" (list Normal / Invert / Mute). Split component/controller, no editor view.

#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComRef, ComWrapper, uid};

pub const LATENCY: usize = 3;
const MODES: [&str; 3] = ["Normal", "Invert", "Mute"];

fn copy_cstring(src: &str, dst: &mut [c_char]) {
    for (d, s) in dst.iter_mut().zip(src.bytes().chain([0])) {
        *d = s as c_char;
    }
}

fn copy_wstring(src: &str, dst: &mut [TChar]) {
    for (d, s) in dst.iter_mut().zip(src.encode_utf16().chain([0])) {
        *d = s as TChar;
    }
}

fn mode_factor(normalized: f64) -> f32 {
    match (normalized * 2.0).round() as i32 {
        0 => 1.0,
        1 => -1.0,
        _ => 0.0,
    }
}

struct Processor {
    gain: AtomicU64,
    mode: AtomicU64,
    channels: Cell<i32>,
    history: RefCell<Vec<Vec<f32>>>,
}

impl Class for Processor {
    type Interfaces = (IComponent, IAudioProcessor);
}

impl Processor {
    const CID: TUID = uid(0x5A1C0DE0, 0x11224B33, 0x8E4F5A6B, 0x7C8D9EAF);
}

impl IPluginBaseTrait for Processor {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for Processor {
    unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
        unsafe { *class_id = Controller::CID };
        kResultOk
    }
    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }
    unsafe fn getBusCount(&self, media: MediaType, _dir: BusDirection) -> i32 {
        i32::from(media == MediaTypes_::kAudio as MediaType)
    }
    unsafe fn getBusInfo(&self, media: MediaType, dir: BusDirection, index: i32, bus: *mut BusInfo) -> tresult {
        if media != MediaTypes_::kAudio as MediaType || index != 0 {
            return kInvalidArgument;
        }
        let bus = unsafe { &mut *bus };
        bus.mediaType = media;
        bus.direction = dir;
        bus.channelCount = self.channels.get();
        copy_wstring("Main", &mut bus.name);
        bus.busType = BusTypes_::kMain as BusType;
        bus.flags = BusInfo_::BusFlags_::kDefaultActive as u32;
        kResultOk
    }
    unsafe fn getRoutingInfo(&self, _i: *mut RoutingInfo, _o: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }
    unsafe fn activateBus(&self, _m: MediaType, _d: BusDirection, _i: i32, _s: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setActive(&self, _state: TBool) -> tresult {
        self.history.borrow_mut().clear();
        kResultOk
    }
    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
}

impl IAudioProcessorTrait for Processor {
    unsafe fn setBusArrangements(&self, inputs: *mut SpeakerArrangement, n_in: i32, outputs: *mut SpeakerArrangement, n_out: i32) -> tresult {
        if n_in != 1 || n_out != 1 {
            return kResultFalse;
        }
        let (i, o) = unsafe { (*inputs, *outputs) };
        if i != o || (i != SpeakerArr::kMono && i != SpeakerArr::kStereo) {
            return kResultFalse;
        }
        self.channels.set(i.count_ones() as i32);
        kResultTrue
    }
    unsafe fn getBusArrangement(&self, _dir: BusDirection, index: i32, arr: *mut SpeakerArrangement) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        unsafe { *arr = if self.channels.get() == 1 { SpeakerArr::kMono } else { SpeakerArr::kStereo } };
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 { kResultOk } else { kNotImplemented }
    }
    unsafe fn getLatencySamples(&self) -> u32 {
        LATENCY as u32
    }
    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _state: TBool) -> tresult {
        kResultOk
    }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let data = unsafe { &*data };
        if let Some(changes) = unsafe { ComRef::from_raw(data.inputParameterChanges) } {
            for i in 0..unsafe { changes.getParameterCount() } {
                let Some(queue) = (unsafe { ComRef::from_raw(changes.getParameterData(i)) }) else { continue };
                let (mut offset, mut value) = (0, 0.0);
                let points = unsafe { queue.getPointCount() };
                if points > 0 && unsafe { queue.getPoint(points - 1, &mut offset, &mut value) } == kResultTrue {
                    match unsafe { queue.getParameterId() } {
                        0 => self.gain.store(value.to_bits(), Ordering::Relaxed),
                        1 => self.mode.store(value.to_bits(), Ordering::Relaxed),
                        _ => {}
                    }
                }
            }
        }
        if data.numInputs != 1 || data.numOutputs != 1 {
            return kResultOk;
        }
        let factor = (f64::from_bits(self.gain.load(Ordering::Relaxed)) * 2.0) as f32 * mode_factor(f64::from_bits(self.mode.load(Ordering::Relaxed)));
        let n = data.numSamples as usize;
        let (ib, ob) = unsafe { (&*data.inputs, &*data.outputs) };
        let ins = unsafe { slice::from_raw_parts(ib.__field0.channelBuffers32, ib.numChannels as usize) };
        let outs = unsafe { slice::from_raw_parts(ob.__field0.channelBuffers32, ob.numChannels as usize) };
        let mut history = self.history.borrow_mut();
        history.resize(outs.len(), vec![0.0; LATENCY]);
        for (ch, (&i, &o)) in ins.iter().zip(outs).enumerate() {
            let (input, output) = unsafe { (slice::from_raw_parts(i, n), slice::from_raw_parts_mut(o, n)) };
            let h = &mut history[ch];
            h.extend(input.iter().map(|s| s * factor));
            output.copy_from_slice(&h[..n]);
            h.drain(..n);
        }
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

struct Controller {
    values: [Cell<f64>; 2],
}

impl Class for Controller {
    type Interfaces = (IEditController,);
}

impl Controller {
    const CID: TUID = uid(0x5A1C0DE1, 0x11224B33, 0x8E4F5A6B, 0x7C8D9EAF);
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn getParameterCount(&self) -> i32 {
        2
    }
    unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
        let info = unsafe { &mut *info };
        let (title, steps, default) = match index {
            0 => ("Gain", 0, 0.5),
            1 => ("Mode", 2, 0.0),
            _ => return kInvalidArgument,
        };
        info.id = index as u32;
        copy_wstring(title, &mut info.title);
        copy_wstring(title, &mut info.shortTitle);
        copy_wstring("", &mut info.units);
        info.stepCount = steps;
        info.defaultNormalizedValue = default;
        info.unitId = 0;
        info.flags = ParameterInfo_::ParameterFlags_::kCanAutomate | if steps > 0 { ParameterInfo_::ParameterFlags_::kIsList } else { 0 };
        kResultOk
    }
    unsafe fn getParamStringByValue(&self, id: u32, value: f64, string: *mut String128) -> tresult {
        let text = match id {
            0 => format!("{:.2}", value * 2.0),
            1 => MODES[((value * 2.0).round() as usize).min(2)].to_owned(),
            _ => return kInvalidArgument,
        };
        copy_wstring(&text, unsafe { &mut *string });
        kResultOk
    }
    unsafe fn getParamValueByString(&self, _id: u32, _string: *mut TChar, _value: *mut f64) -> tresult {
        kNotImplemented
    }
    unsafe fn normalizedParamToPlain(&self, id: u32, value: f64) -> f64 {
        if id == 0 { value * 2.0 } else { (value * 2.0).round() }
    }
    unsafe fn plainParamToNormalized(&self, _id: u32, plain: f64) -> f64 {
        plain / 2.0
    }
    unsafe fn getParamNormalized(&self, id: u32) -> f64 {
        self.values.get(id as usize).map_or(0.0, Cell::get)
    }
    unsafe fn setParamNormalized(&self, id: u32, value: f64) -> tresult {
        match self.values.get(id as usize) {
            Some(c) => {
                c.set(value);
                kResultOk
            }
            None => kInvalidArgument,
        }
    }
    unsafe fn setComponentHandler(&self, _handler: *mut IComponentHandler) -> tresult {
        kResultOk
    }
    unsafe fn createView(&self, _name: *const c_char) -> *mut IPlugView {
        ptr::null_mut()
    }
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory,);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        let info = unsafe { &mut *info };
        copy_cstring("ModBox21 tests", &mut info.vendor);
        copy_cstring("", &mut info.url);
        copy_cstring("", &mut info.email);
        info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as int32;
        kResultOk
    }
    unsafe fn countClasses(&self) -> i32 {
        2
    }
    unsafe fn getClassInfo(&self, index: i32, info: *mut PClassInfo) -> tresult {
        let info = unsafe { &mut *info };
        let (cid, category) = match index {
            0 => (Processor::CID, "Audio Module Class"),
            1 => (Controller::CID, "Component Controller Class"),
            _ => return kInvalidArgument,
        };
        info.cid = cid;
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstring(category, &mut info.category);
        copy_cstring("Voice Fixture", &mut info.name);
        kResultOk
    }
    unsafe fn createInstance(&self, cid: FIDString, iid: FIDString, obj: *mut *mut c_void) -> tresult {
        let instance = match unsafe { *(cid as *const TUID) } {
            Processor::CID => ComWrapper::new(Processor {
                gain: AtomicU64::new(0.5f64.to_bits()),
                mode: AtomicU64::new(0f64.to_bits()),
                channels: Cell::new(2),
                history: RefCell::new(Vec::new()),
            })
            .to_com_ptr::<FUnknown>(),
            Controller::CID => ComWrapper::new(Controller { values: [Cell::new(0.5), Cell::new(0.0)] }).to_com_ptr::<FUnknown>(),
            _ => None,
        };
        match instance {
            Some(i) => unsafe { ((*(*i.as_ptr()).vtbl).queryInterface)(i.as_ptr(), iid as *mut TUID, obj) },
            None => kInvalidArgument,
        }
    }
}

#[cfg(windows)]
#[unsafe(no_mangle)]
extern "system" fn InitDll() -> bool {
    true
}

#[cfg(windows)]
#[unsafe(no_mangle)]
extern "system" fn ExitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory).to_com_ptr::<IPluginFactory>().map_or(ptr::null_mut(), |p| p.into_raw())
}
