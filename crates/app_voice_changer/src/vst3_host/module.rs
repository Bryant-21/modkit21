//! A minimal VST3 host over the `vst3` bindings that renders a mono buffer offline.

#![allow(non_snake_case)]

use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::ptr;

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};

pub const BLOCK: usize = 512;

fn utf16(s: &[TChar]) -> String {
    let len = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..len])
}

fn copy_wstring(src: &str, dst: &mut [TChar]) {
    let mut n = 0;
    for (d, s) in dst.iter_mut().zip(src.encode_utf16()) {
        *d = s as TChar;
        n += 1;
    }
    if let Some(last) = dst.get_mut(n.min(dst.len() - 1)) {
        *last = 0;
    }
}

/// The DLL inside a `.vst3` path: the file itself, or `<bundle>/Contents/x86_64-win/<name>.vst3`.
pub fn module_binary(path: &Path) -> PathBuf {
    if path.is_dir() {
        let name = path.file_name().unwrap_or_default();
        path.join("Contents").join("x86_64-win").join(name)
    } else {
        path.to_path_buf()
    }
}

struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        unsafe { copy_wstring("ModBox21", &mut *name) };
        kResultOk
    }

    unsafe fn createInstance(&self, _cid: *mut TUID, _iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        unsafe { *obj = ptr::null_mut() };
        kResultFalse
    }
}

struct ValueQueue {
    id: ParamID,
    points: RefCell<Vec<(i32, f64)>>,
}

impl Class for ValueQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ValueQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id
    }

    unsafe fn getPointCount(&self) -> int32 {
        self.points.borrow().len() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        match self.points.borrow().get(index as usize) {
            Some(&(o, v)) => {
                unsafe {
                    *offset = o;
                    *value = v;
                }
                kResultTrue
            }
            None => kResultFalse,
        }
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let mut points = self.points.borrow_mut();
        points.push((offset, value));
        if !index.is_null() {
            unsafe { *index = points.len() as int32 - 1 };
        }
        kResultTrue
    }
}

/// Parameter changes handed to `process`; each queue holds a single point at offset 0.
struct ParamChanges {
    queues: Vec<ComWrapper<ValueQueue>>,
}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.queues.len() as int32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        self.queues.get(index as usize).and_then(|q| q.as_com_ref::<IParamValueQueue>()).map_or(ptr::null_mut(), |r| r.as_ptr())
    }

    unsafe fn addParameterData(&self, _id: *const ParamID, _index: *mut int32) -> *mut IParamValueQueue {
        ptr::null_mut()
    }
}

#[derive(Debug, Clone)]
pub struct ParamDesc {
    pub id: u32,
    pub title: String,
    pub step_count: i32,
    pub default_normalized: f64,
}

/// A loaded module. Dropping it unloads the DLL, so instances must be dropped first.
pub struct Module {
    factory: ComPtr<IPluginFactory>,
    library: libloading::Library,
}

impl Module {
    pub fn load(path: &Path) -> Result<Self, String> {
        let binary = module_binary(path);
        // SAFETY: loading a plugin runs its DllMain; that is what hosting a third-party plugin means.
        let library = unsafe { libloading::Library::new(&binary) }.map_err(|e| format!("{}: {e}", binary.display()))?;
        unsafe {
            if let Ok(init) = library.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0") {
                init();
            }
            let get: libloading::Symbol<unsafe extern "system" fn() -> *mut IPluginFactory> =
                library.get(b"GetPluginFactory\0").map_err(|e| format!("GetPluginFactory: {e}"))?;
            let factory = ComPtr::from_raw(get()).ok_or("GetPluginFactory returned null")?;
            Ok(Self { factory, library })
        }
    }

    fn create<I: Interface>(&self, cid: &TUID) -> Option<ComPtr<I>> {
        let mut obj: *mut c_void = ptr::null_mut();
        let iid = I::IID;
        let r = unsafe { self.factory.createInstance(cid.as_ptr(), iid.as_ptr() as FIDString, &mut obj) };
        if r != kResultOk { None } else { unsafe { ComPtr::from_raw(obj as *mut I) } }
    }

    fn audio_class(&self) -> Option<TUID> {
        let count = unsafe { self.factory.countClasses() };
        (0..count).find_map(|i| {
            let mut info: PClassInfo = unsafe { std::mem::zeroed() };
            if unsafe { self.factory.getClassInfo(i, &mut info) } != kResultOk {
                return None;
            }
            let category = unsafe { CStr::from_ptr(info.category.as_ptr()) }.to_string_lossy();
            (category == "Audio Module Class").then_some(info.cid)
        })
    }

    pub fn instantiate(&self) -> Result<Instance, String> {
        let cid = self.audio_class().ok_or("no audio module class")?;
        let component: ComPtr<IComponent> = self.create(&cid).ok_or("could not create the audio component")?;
        let host = ComWrapper::new(HostApp);
        let host_ptr = host.as_com_ref::<IHostApplication>().ok_or("host context")?.as_ptr() as *mut FUnknown;
        if unsafe { component.initialize(host_ptr) } != kResultOk {
            return Err("component initialize failed".into());
        }
        let (controller, separate) = match component.cast::<IEditController>() {
            Some(c) => (Some(c), false),
            None => {
                let mut ccid: TUID = [0; 16];
                let created = if unsafe { component.getControllerClassId(&mut ccid) } == kResultOk { self.create::<IEditController>(&ccid) } else { None };
                if let Some(c) = &created {
                    unsafe { c.initialize(host_ptr) };
                }
                (created, true)
            }
        };
        let mut instance = Instance { component, controller, separate, host, connected: false };
        instance.connect();
        Ok(instance)
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            if let Ok(exit) = self.library.get::<unsafe extern "system" fn() -> bool>(b"ExitDll\0") {
                exit();
            }
        }
    }
}

pub struct Instance {
    pub component: ComPtr<IComponent>,
    pub controller: Option<ComPtr<IEditController>>,
    separate: bool,
    host: ComWrapper<HostApp>,
    connected: bool,
}

impl Instance {
    /// Component <-> controller messaging for split plugins (their editors rely on it).
    fn connect(&mut self) {
        let (Some(controller), true) = (&self.controller, self.separate) else { return };
        if let (Some(a), Some(b)) = (self.component.cast::<IConnectionPoint>(), controller.cast::<IConnectionPoint>()) {
            unsafe {
                a.connect(b.as_ptr());
                b.connect(a.as_ptr());
            }
            self.connected = true;
        }
    }

    pub fn parameters(&self) -> Vec<ParamDesc> {
        let Some(c) = &self.controller else { return Vec::new() };
        let count = unsafe { c.getParameterCount() };
        (0..count)
            .filter_map(|i| {
                let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
                if unsafe { c.getParameterInfo(i, &mut info) } != kResultOk {
                    return None;
                }
                use ParameterInfo_::ParameterFlags_::*;
                if info.flags & (kIsReadOnly | kIsHidden | kIsBypass) != 0 {
                    return None;
                }
                Some(ParamDesc { id: info.id, title: utf16(&info.title), step_count: info.stepCount, default_normalized: info.defaultNormalizedValue })
            })
            .collect()
    }

    pub fn to_plain(&self, id: u32, normalized: f64) -> f64 {
        self.controller.as_ref().map_or(normalized, |c| unsafe { c.normalizedParamToPlain(id, normalized) })
    }

    pub fn to_normalized(&self, id: u32, plain: f64) -> f64 {
        self.controller.as_ref().map_or(plain, |c| unsafe { c.plainParamToNormalized(id, plain) })
    }

    pub fn value_string(&self, id: u32, normalized: f64) -> String {
        let Some(c) = &self.controller else { return String::new() };
        let mut s: String128 = [0; 128];
        if unsafe { c.getParamStringByValue(id, normalized, &mut s) } == kResultOk { utf16(&s) } else { String::new() }
    }

    pub fn get_normalized(&self, id: u32) -> f64 {
        self.controller.as_ref().map_or(0.0, |c| unsafe { c.getParamNormalized(id) })
    }

    pub fn set_normalized(&self, id: u32, value: f64) {
        if let Some(c) = &self.controller {
            unsafe { c.setParamNormalized(id, value) };
        }
    }

    pub fn create_view(&self) -> Option<ComPtr<IPlugView>> {
        let c = self.controller.as_ref()?;
        unsafe { ComPtr::from_raw(c.createView(c"editor".as_ptr() as FIDString)) }
    }

    /// Main audio bus channel counts after asking for mono, then stereo.
    fn arrange(&self, processor: &ComPtr<IAudioProcessor>) -> (Vec<i32>, Vec<i32>) {
        let bus_count = |dir| unsafe { self.component.getBusCount(MediaTypes_::kAudio as MediaType, dir) };
        let (n_in, n_out) = (bus_count(BusDirections_::kInput as BusDirection), bus_count(BusDirections_::kOutput as BusDirection));
        for arr in [SpeakerArr::kMono, SpeakerArr::kStereo] {
            let mut ins = vec![arr; n_in as usize];
            let mut outs = vec![arr; n_out as usize];
            if unsafe { processor.setBusArrangements(ins.as_mut_ptr(), n_in, outs.as_mut_ptr(), n_out) } == kResultTrue {
                break;
            }
        }
        let channels = |dir, n: i32| {
            (0..n)
                .map(|i| {
                    let mut arr: SpeakerArrangement = 0;
                    unsafe { processor.getBusArrangement(dir, i, &mut arr) };
                    arr.count_ones() as i32
                })
                .collect::<Vec<_>>()
        };
        (channels(BusDirections_::kInput as BusDirection, n_in), channels(BusDirections_::kOutput as BusDirection, n_out))
    }

    /// Renders mono `audio` offline: every input channel gets the signal, output channel 0 is kept; `params`
    /// are `(id, normalized)` sent first.
    pub fn process_mono(&self, audio: &[f32], sample_rate: f64, params: &[(u32, f64)]) -> Result<Vec<f32>, String> {
        let processor = self.component.cast::<IAudioProcessor>().ok_or("no IAudioProcessor")?;
        let (in_ch, out_ch) = self.arrange(&processor);
        if out_ch.first().copied().unwrap_or(0) == 0 {
            return Err("plugin has no audio output".into());
        }
        for (dir, n) in [(BusDirections_::kInput, in_ch.len()), (BusDirections_::kOutput, out_ch.len())] {
            for i in 0..n {
                unsafe { self.component.activateBus(MediaTypes_::kAudio as MediaType, dir as BusDirection, i as i32, 1) };
            }
        }
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kOffline as int32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as int32,
            maxSamplesPerBlock: BLOCK as int32,
            sampleRate: sample_rate,
        };
        if unsafe { processor.setupProcessing(&mut setup) } != kResultOk {
            return Err("setupProcessing failed".into());
        }
        for &(id, v) in params {
            self.set_normalized(id, v);
        }
        unsafe {
            self.component.setActive(1);
            processor.setProcessing(1);
        }
        let latency = unsafe { processor.getLatencySamples() } as usize;
        let total = audio.len() + latency;

        let mut in_bufs: Vec<Vec<Vec<f32>>> = in_ch.iter().map(|&c| vec![vec![0.0; BLOCK]; c as usize]).collect();
        let mut out_bufs: Vec<Vec<Vec<f32>>> = out_ch.iter().map(|&c| vec![vec![0.0; BLOCK]; c as usize]).collect();
        let mut out = Vec::with_capacity(total);
        let mut first = true;
        let mut pos = 0;
        while pos < total {
            let n = BLOCK.min(total - pos);
            for (bus, chans) in in_bufs.iter_mut().enumerate() {
                for ch in chans.iter_mut() {
                    for (i, s) in ch.iter_mut().enumerate().take(n) {
                        *s = if bus == 0 { audio.get(pos + i).copied().unwrap_or(0.0) } else { 0.0 };
                    }
                }
            }
            let mut in_ptrs: Vec<Vec<*mut f32>> = in_bufs.iter_mut().map(|b| b.iter_mut().map(|c| c.as_mut_ptr()).collect()).collect();
            let mut out_ptrs: Vec<Vec<*mut f32>> = out_bufs.iter_mut().map(|b| b.iter_mut().map(|c| c.as_mut_ptr()).collect()).collect();
            let mut ins: Vec<AudioBusBuffers> = in_ptrs
                .iter_mut()
                .map(|p| AudioBusBuffers { numChannels: p.len() as i32, silenceFlags: 0, __field0: AudioBusBuffers__type0 { channelBuffers32: p.as_mut_ptr() } })
                .collect();
            let mut outs: Vec<AudioBusBuffers> = out_ptrs
                .iter_mut()
                .map(|p| AudioBusBuffers { numChannels: p.len() as i32, silenceFlags: 0, __field0: AudioBusBuffers__type0 { channelBuffers32: p.as_mut_ptr() } })
                .collect();
            let changes = ComWrapper::new(ParamChanges {
                queues: if first {
                    params.iter().map(|&(id, v)| ComWrapper::new(ValueQueue { id, points: RefCell::new(vec![(0, v)]) })).collect()
                } else {
                    Vec::new()
                },
            });
            let changes_ptr = changes.as_com_ref::<IParameterChanges>().map_or(ptr::null_mut(), |r| r.as_ptr());
            let mut data = ProcessData {
                processMode: ProcessModes_::kOffline as int32,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as int32,
                numSamples: n as int32,
                numInputs: ins.len() as int32,
                numOutputs: outs.len() as int32,
                inputs: if ins.is_empty() { ptr::null_mut() } else { ins.as_mut_ptr() },
                outputs: outs.as_mut_ptr(),
                inputParameterChanges: changes_ptr,
                outputParameterChanges: ptr::null_mut(),
                inputEvents: ptr::null_mut(),
                outputEvents: ptr::null_mut(),
                processContext: ptr::null_mut(),
            };
            let r = unsafe { processor.process(&mut data) };
            if r != kResultOk {
                return Err(format!("process failed ({r})"));
            }
            first = false;
            out.extend_from_slice(&out_bufs[0][0][..n]);
            pos += n;
        }
        unsafe {
            processor.setProcessing(0);
            self.component.setActive(0);
        }
        Ok(out.split_off(latency.min(out.len())))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            if self.connected
                && let (Some(c), Some(a)) = (&self.controller, self.component.cast::<IConnectionPoint>())
                && let Some(b) = c.cast::<IConnectionPoint>()
            {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let (true, Some(c)) = (self.separate, &self.controller) {
                c.terminate();
            }
            self.component.terminate();
        }
        let _ = &self.host;
    }
}
