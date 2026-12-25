//! Windows' Remote Desktop control, and the little that an ActiveX control wants from the window
//! it sits in. What can be asked for by name is, as a wrong name is an error, and a wrong place in
//! a table of functions is a crash.
#![allow(unsafe_code, non_snake_case)]
// The attributes write code that Clippy has opinions on.
#![allow(clippy::inline_always, clippy::ref_as_ptr)]

use std::cell::Cell;
use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Foundation::{
    E_NOINTERFACE, E_NOTIMPL, E_POINTER, HMODULE, HWND, LPARAM, RECT, S_FALSE, SIZE, VARIANT_BOOL,
    WPARAM,
};
use windows::Win32::System::Com::{
    DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS,
    EXCEPINFO, IClassFactory, IConnectionPoint, IConnectionPointContainer, IDispatch,
    IDispatch_Impl, IDispatch_Vtbl, IMoniker, ITypeInfo,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Ole::{
    DISPID_PROPERTYPUT, IOleClientSite, IOleClientSite_Impl, IOleContainer,
    IOleInPlaceActiveObject, IOleInPlaceFrame, IOleInPlaceFrame_Impl, IOleInPlaceObject,
    IOleInPlaceSite, IOleInPlaceSite_Impl, IOleInPlaceUIWindow, IOleInPlaceUIWindow_Impl,
    IOleObject, IOleWindow_Impl, LoadTypeLibEx, OLECLOSE_NOSAVE, OLEGETMONIKER,
    OLEINPLACEFRAMEINFO, OLEIVERB_INPLACEACTIVATE, OLEIVERB_UIACTIVATE, OLEMENUGROUPWIDTHS,
    OLEWHICHMK, REGKIND_NONE,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Variant::{
    VARIANT, VT_BOOL, VT_BSTR, VT_DISPATCH, VT_ERROR, VT_I2, VT_I4, VT_INT, VT_UI4, VT_UINT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, HMENU, MSG, PostMessageW};
use windows::core::{
    BOOL, BSTR, Error, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, OutRef, PCWSTR, Ref,
    Result, implement, interface, s,
};
use windows_core::IUnknownImpl;
use zeroize::Zeroizing;

use crate::wire::Connect;

/// The control as Windows 10 has it, and as Windows 8.1 does.
const KINDS: [GUID; 2] = [
    GUID::from_u128(0xa0c63c30_f08d_4ab4_907c_34905d770c7d),
    GUID::from_u128(0x8b918b82_7985_4c24_89df_c33ad2bbfbcd),
];

/// Check who the server is. If that can't be told, Windows shows its certificate and asks.
const ASK_ABOUT_STRANGERS: i32 = 2;
/// The numbers for this in Windows are "locally", "remotely" and "remotely in full screen".
const KEYS_THERE_IN_FULL_SCREEN: i32 = 2;

/// What the control says, by number. Those that are not here it is asked for by name.
pub mod events {
    pub const CONNECTED: i32 = 2;
    pub const SIGNED_IN: i32 = 3;
    pub const DISCONNECTED: i32 = 4;
    pub const FULL_SCREEN: i32 = 5;
    pub const FULL_SCREEN_LEFT: i32 = 6;
    pub const FATAL: i32 = 10;
    /// The desktop has another size. Its value is what [`super::pair`] makes of it.
    pub const RESIZED: i32 = 12;
}

/// Two sizes as one number, and back.
fn pair(width: i32, height: i32) -> isize {
    ((width as u32 as u64) << 32 | u64::from(height as u32)) as isize
}

pub fn sizes_of(pair: isize) -> (u32, u32) {
    ((pair as u64 >> 32) as u32, pair as u32)
}

/// What the control's events look like. They all come through `Invoke`.
#[interface("336d5562-efa8-482e-8cb3-c5c0fc7a7db6")]
unsafe trait IMsTscAxEvents: IDispatch {}

/// Settings that have no function of their own.
#[interface("302d8188-0052-4807-806a-362b628f9ac5")]
unsafe trait IMsRdpExtendedSettings: IUnknown {
    unsafe fn put_Property(&self, name: *const u16, value: *const VARIANT) -> HRESULT;
    unsafe fn get_Property(&self, name: *const u16, value: *mut VARIANT) -> HRESULT;
}

/// The first functions of what scripts in a web page may not have.
#[interface("2f079c4c-87b2-4afd-97ab-20cdb43038ae")]
unsafe trait IMsRdpClientNonScriptable: IUnknown {
    unsafe fn put_ClearTextPassword(&self, password: *const u16) -> HRESULT;
    unsafe fn put_PortablePassword(&self, password: *const u16) -> HRESULT;
    unsafe fn get_PortablePassword(&self, password: *mut *mut u16) -> HRESULT;
    unsafe fn put_PortableSalt(&self, salt: *const u16) -> HRESULT;
    unsafe fn get_PortableSalt(&self, salt: *mut *mut u16) -> HRESULT;
    unsafe fn put_BinaryPassword(&self, password: *const u16) -> HRESULT;
    unsafe fn get_BinaryPassword(&self, password: *mut *mut u16) -> HRESULT;
    unsafe fn put_BinarySalt(&self, salt: *const u16) -> HRESULT;
    unsafe fn get_BinarySalt(&self, salt: *mut *mut u16) -> HRESULT;
    unsafe fn ResetPassword(&self) -> HRESULT;
    unsafe fn NotifyRedirectDeviceChange(&self, wparam: usize, lparam: isize) -> HRESULT;
    unsafe fn SendKeys(&self, count: i32, up: *const VARIANT_BOOL, keys: *const i32) -> HRESULT;
}

/// The same with what came up to Windows 7: five versions, each with the functions of the one before.
/// Only the last ones are used. The others keep them in their places.
#[interface("4f6996d5-d7b1-412c-b0ff-063718566907")]
unsafe trait IMsRdpClientNonScriptable5: IMsRdpClientNonScriptable {
    // Version 2.
    unsafe fn put_UIParentWindowHandle(&self, value: isize) -> HRESULT;
    unsafe fn get_UIParentWindowHandle(&self, value: *mut isize) -> HRESULT;
    // Version 3.
    unsafe fn put_ShowRedirectionWarningDialog(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_ShowRedirectionWarningDialog(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_PromptForCredentials(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_PromptForCredentials(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_NegotiateSecurityLayer(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_NegotiateSecurityLayer(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_EnableCredSspSupport(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_EnableCredSspSupport(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_RedirectDynamicDrives(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_RedirectDynamicDrives(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_RedirectDynamicDevices(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_RedirectDynamicDevices(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn get_DeviceCollection(&self, value: *mut *mut c_void) -> HRESULT;
    unsafe fn get_DriveCollection(&self, value: *mut *mut c_void) -> HRESULT;
    unsafe fn put_WarnAboutSendingCredentials(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_WarnAboutSendingCredentials(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_WarnAboutClipboardRedirection(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_WarnAboutClipboardRedirection(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_ConnectionBarText(&self, value: *const u16) -> HRESULT;
    unsafe fn get_ConnectionBarText(&self, value: *mut *mut u16) -> HRESULT;
    // Version 4.
    unsafe fn put_RedirectionWarningType(&self, value: i32) -> HRESULT;
    unsafe fn get_RedirectionWarningType(&self, value: *mut i32) -> HRESULT;
    unsafe fn put_MarkRdpSettingsSecure(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_MarkRdpSettingsSecure(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_PublisherCertificateChain(&self, value: *const VARIANT) -> HRESULT;
    unsafe fn get_PublisherCertificateChain(&self, value: *mut VARIANT) -> HRESULT;
    unsafe fn put_WarnAboutPrinterRedirection(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_WarnAboutPrinterRedirection(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_AllowCredentialSaving(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_AllowCredentialSaving(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_PromptForCredsOnClient(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_PromptForCredsOnClient(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_LaunchedViaClientShellInterface(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_LaunchedViaClientShellInterface(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_TrustedZoneSite(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_TrustedZoneSite(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    // Version 5.
    unsafe fn put_UseMultimon(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_UseMultimon(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn get_RemoteMonitorCount(&self, value: *mut u32) -> HRESULT;
    unsafe fn GetRemoteMonitorsBoundingBox(
        &self,
        left: *mut i32,
        top: *mut i32,
        right: *mut i32,
        bottom: *mut i32,
    ) -> HRESULT;
    unsafe fn get_RemoteMonitorLayoutMatchesLocal(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_DisableConnectionBar(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn put_DisableRemoteAppCapsCheck(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_DisableRemoteAppCapsCheck(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_WarnAboutDirectXRedirection(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_WarnAboutDirectXRedirection(&self, value: *mut VARIANT_BOOL) -> HRESULT;
    unsafe fn put_AllowPromptingForCredentials(&self, value: VARIANT_BOOL) -> HRESULT;
    unsafe fn get_AllowPromptingForCredentials(&self, value: *mut VARIANT_BOOL) -> HRESULT;
}

/// Passes the control's events on to the window as messages, so that they are dealt with once the
/// control is done with what it is doing.
#[implement(IMsTscAxEvents)]
struct Listener {
    window: HWND,
    message: u32,
}

impl IMsTscAxEvents_Impl for Listener_Impl {}

impl IDispatch_Impl for Listener_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }

    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }

    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(
        &self,
        event: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        given: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        // SAFETY: the control gives as many values as it says, for as long as this takes.
        let values = unsafe {
            given
                .as_ref()
                .filter(|g| g.cArgs > 0 && !g.rgvarg.is_null())
                .map_or(&[][..], |g| {
                    std::slice::from_raw_parts(g.rgvarg, g.cArgs as usize)
                })
        };
        // They come last first.
        let value = match (event, values) {
            (events::RESIZED, [height, width]) => {
                pair(number(width).unwrap_or(0), number(height).unwrap_or(0))
            }
            (_, [last, ..]) => number(last).unwrap_or(0) as isize,
            _ => 0,
        };
        let what = event as usize;
        // SAFETY: a plain call. If the window is gone, so is the interest.
        unsafe {
            let _ = PostMessageW(Some(self.window), self.message, WPARAM(what), LPARAM(value));
        }
        Ok(())
    }
}

/// What the control finds around it: a window of a certain size, without menus or toolbars.
#[implement(IOleClientSite, IOleInPlaceSite, IOleInPlaceFrame)]
struct Site {
    window: HWND,
}

fn room(window: HWND) -> RECT {
    let mut room = RECT::default();
    // SAFETY: a plain call. Of a window that is gone, there is no room.
    let _ = unsafe { GetClientRect(window, &mut room) };
    room
}

impl IOleClientSite_Impl for Site_Impl {
    fn SaveObject(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetMoniker(&self, _: &OLEGETMONIKER, _: &OLEWHICHMK) -> Result<IMoniker> {
        Err(E_NOTIMPL.into())
    }
    fn GetContainer(&self) -> Result<IOleContainer> {
        Err(E_NOINTERFACE.into())
    }
    fn ShowObject(&self) -> Result<()> {
        Ok(())
    }
    fn OnShowWindow(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn RequestNewObjectLayout(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleWindow_Impl for Site_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.window)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleInPlaceSite_Impl for Site_Impl {
    fn CanInPlaceActivate(&self) -> Result<()> {
        Ok(())
    }
    fn OnInPlaceActivate(&self) -> Result<()> {
        Ok(())
    }
    fn OnUIActivate(&self) -> Result<()> {
        Ok(())
    }
    fn GetWindowContext(
        &self,
        frame: OutRef<IOleInPlaceFrame>,
        document: OutRef<IOleInPlaceUIWindow>,
        place: *mut RECT,
        clip: *mut RECT,
        info: *mut OLEINPLACEFRAMEINFO,
    ) -> Result<()> {
        if place.is_null() || clip.is_null() || info.is_null() {
            return Err(E_POINTER.into());
        }
        frame.write(Some(self.to_interface()))?;
        document.write(None)?;
        let room = room(self.window);
        // SAFETY: none of them is null, and the caller has room for what it asked for.
        unsafe {
            place.write(room);
            clip.write(room);
            (*info).fMDIApp = false.into();
            (*info).hwndFrame = self.window;
            (*info).haccel = Default::default();
            (*info).cAccelEntries = 0;
        }
        Ok(())
    }
    fn Scroll(&self, _: &SIZE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn OnUIDeactivate(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn OnInPlaceDeactivate(&self) -> Result<()> {
        Ok(())
    }
    fn DiscardUndoState(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn DeactivateAndUndo(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn OnPosRectChange(&self, _: *const RECT) -> Result<()> {
        // It is as large as the window, whatever it would like.
        Ok(())
    }
}

impl IOleInPlaceUIWindow_Impl for Site_Impl {
    fn GetBorder(&self) -> Result<RECT> {
        Err(E_NOTIMPL.into())
    }
    fn RequestBorderSpace(&self, _: *const RECT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetBorderSpace(&self, _: *const RECT) -> Result<()> {
        Ok(())
    }
    fn SetActiveObject(&self, _: Ref<IOleInPlaceActiveObject>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
}

impl IOleInPlaceFrame_Impl for Site_Impl {
    fn InsertMenus(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenu(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        Ok(())
    }
    fn RemoveMenus(&self, _: HMENU) -> Result<()> {
        Ok(())
    }
    fn SetStatusText(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAccelerator(&self, _: *const MSG, _: u16) -> Result<()> {
        Err(S_FALSE.into())
    }
}

/// Any control in a window.
struct Hosted {
    window: HWND,
    object: IOleObject,
    place: IOleInPlaceObject,
    /// Where in the window it is.
    room: Cell<RECT>,
}

impl Hosted {
    fn new(window: HWND, object: IOleObject) -> Result<Hosted> {
        let site: IOleClientSite = Site { window }.into();
        let room = room(window);
        // SAFETY: calls to a live object, with values that outlive them.
        unsafe {
            object.SetClientSite(&site)?;
            let verb = OLEIVERB_INPLACEACTIVATE.0;
            object.DoVerb(verb, std::ptr::null(), &site, 0, window, &room)?;
            let place = object.cast()?;
            Ok(Hosted {
                window,
                object,
                place,
                room: Cell::new(room),
            })
        }
    }

    fn fit(&self, room: RECT) {
        self.room.set(room);
        // SAFETY: as above.
        let _ = unsafe { self.place.SetObjectRects(&room, &room) };
    }

    fn focus(&self) {
        // SAFETY: as above.
        unsafe {
            let Ok(site) = self.object.GetClientSite() else {
                return;
            };
            let room = self.room.get();
            let verb = OLEIVERB_UIACTIVATE.0;
            let _ = self
                .object
                .DoVerb(verb, std::ptr::null(), &site, 0, self.window, &room);
            if let Ok(inner) = self.place.GetWindow() {
                let _ = SetFocus(Some(inner));
            }
        }
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        // SAFETY: as above. The site is let go of, or the two would keep each other.
        unsafe {
            let _ = self.place.InPlaceDeactivate();
            let _ = self.object.Close(OLECLOSE_NOSAVE);
            let _ = self.object.SetClientSite(None);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Looks up a name, and does something with it.
fn invoke(
    object: &IDispatch,
    name: &str,
    how: DISPATCH_FLAGS,
    values: &mut [VARIANT],
) -> Result<VARIANT> {
    let name = wide(name);
    let (mut id, mut result) = (0, VARIANT::default());
    let mut put = DISPID_PROPERTYPUT;
    // Values go in last first.
    values.reverse();
    let mut given = DISPPARAMS {
        rgvarg: values.as_mut_ptr(),
        cArgs: values.len() as u32,
        ..Default::default()
    };
    if how == DISPATCH_PROPERTYPUT {
        given.rgdispidNamedArgs = &mut put;
        given.cNamedArgs = 1;
    }
    // SAFETY: the name ends with a zero, and everything pointed to outlives the calls.
    unsafe {
        object.GetIDsOfNames(&GUID::zeroed(), &PCWSTR(name.as_ptr()), 1, 0, &mut id)?;
        let result = Some(&raw mut result);
        object.Invoke(id, &GUID::zeroed(), 0, how, &given, result, None, None)?;
    }
    Ok(result)
}

fn put(object: &IDispatch, name: &str, value: impl Into<VARIANT>) -> Result<()> {
    invoke(object, name, DISPATCH_PROPERTYPUT, &mut [value.into()]).map(drop)
}

fn get(object: &IDispatch, name: &str) -> Result<VARIANT> {
    invoke(object, name, DISPATCH_PROPERTYGET, &mut [])
}

fn part(object: &IDispatch, name: &str) -> Result<IDispatch> {
    let value = get(object, name)?;
    if value.vt() != VT_DISPATCH {
        return Err(E_NOINTERFACE.into());
    }
    // SAFETY: the kind says what is in it.
    let inner = unsafe { (*value.Anonymous.Anonymous.Anonymous.pdispVal).clone() };
    inner.ok_or_else(|| E_POINTER.into())
}

/// A number or a yes or no. Read as it is, without the conversions of `propsys.dll`.
fn number(value: &VARIANT) -> Option<i32> {
    // SAFETY: the kind says what is in it.
    unsafe {
        let inner = &value.Anonymous.Anonymous.Anonymous;
        match value.vt() {
            VT_I4 | VT_INT | VT_ERROR => Some(inner.lVal),
            VT_UI4 | VT_UINT => Some(inner.ulVal as i32),
            VT_I2 => Some(inner.iVal.into()),
            VT_BOOL => Some(inner.boolVal.as_bool().into()),
            _ => None,
        }
    }
}

fn words(value: &VARIANT) -> Option<String> {
    // SAFETY: the kind says what is in it.
    (value.vt() == VT_BSTR)
        .then(|| unsafe { (*value.Anonymous.Anonymous.Anonymous.bstrVal).to_string() })
}

/// The control's library. Never unloaded: the process ends with the desktop.
struct Library {
    module: HMODULE,
    path: PathBuf,
}

impl Library {
    /// Straight from Windows' own folder. The usual way looks the file up in the registry, where
    /// any program of the user can put another one.
    fn open() -> Result<Library> {
        let mut folder = [0; 260];
        // SAFETY: the buffer has the size it comes with.
        let long = unsafe { GetSystemDirectoryW(Some(&mut folder)) } as usize;
        let folder = folder.get(..long).filter(|f| !f.is_empty());
        let folder = String::from_utf16_lossy(folder.ok_or_else(Error::from_thread)?);
        let path = PathBuf::from(folder).join("mstscax.dll");
        let name = wide(&path.to_string_lossy());
        // SAFETY: the name ends with a zero.
        let module =
            unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)? };
        Ok(Library { module, path })
    }

    fn control(&self) -> Result<IOleObject> {
        type GetClassObject =
            unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
        // SAFETY: every library with controls has this function, and it always looks like this.
        // What comes back is owned at once.
        unsafe {
            let get = GetProcAddress(self.module, s!("DllGetClassObject"));
            let get = get.ok_or_else(Error::from_thread)?;
            let get: GetClassObject = std::mem::transmute(get);
            let mut last = Error::from(E_NOTIMPL);
            for kind in KINDS {
                let mut factory = std::ptr::null_mut();
                match get(&kind, &IClassFactory::IID, &mut factory).ok() {
                    Ok(()) if !factory.is_null() => {
                        return IClassFactory::from_raw(factory).CreateInstance(None);
                    }
                    Ok(()) => {}
                    Err(e) => last = e,
                }
            }
            Err(last)
        }
    }

    /// The number of an event. Not every Windows has every one.
    fn event(&self, name: &str) -> Option<i32> {
        let (path, name) = (wide(&self.path.to_string_lossy()), wide(name));
        let mut id = 0;
        // SAFETY: both texts end with a zero, and there is one name and room for one number.
        unsafe {
            let library = LoadTypeLibEx(PCWSTR(path.as_ptr()), REGKIND_NONE).ok()?;
            let events = library.GetTypeInfoOfGuid(&IMsTscAxEvents::IID).ok()?;
            events
                .GetIDsOfNames(&PCWSTR(name.as_ptr()), 1, &mut id)
                .ok()?;
        }
        Some(id)
    }
}

/// The desktop in its window.
pub struct Control {
    // Dropped in this order: first nothing more is heard from it, then it goes.
    _ears: Ears,
    client: IDispatch,
    hosted: Hosted,
    /// The number of the event for wanting out, if this Windows has it.
    pub released: Option<i32>,
}

struct Ears(IConnectionPoint, u32);

impl Drop for Ears {
    fn drop(&mut self) {
        // SAFETY: the number came from the same connection point.
        let _ = unsafe { self.0.Unadvise(self.1) };
    }
}

impl Control {
    /// Puts the control into `window`, which gets its events as `message`: the number of the
    /// event, and the first of its values.
    pub fn new(window: HWND, message: u32) -> Result<Control> {
        let library = Library::open()?;
        let hosted = Hosted::new(window, library.control()?)?;
        let client: IDispatch = hosted.object.cast()?;
        let listener: IUnknown = Listener { window, message }.into();
        // SAFETY: calls to live objects.
        let ears = unsafe {
            let points: IConnectionPointContainer = client.cast()?;
            let point = points.FindConnectionPoint(&IMsTscAxEvents::IID)?;
            let number = point.Advise(&listener)?;
            Ears(point, number)
        };
        Ok(Control {
            _ears: ears,
            client,
            hosted,
            released: library.event("OnFocusReleased"),
        })
    }

    /// Everything that keeps this computer to itself has to work, or there is no connection. What
    /// only makes it nicer may be missing from an older Windows.
    pub fn connect(&self, to: &Connect) -> Result<()> {
        let client = &self.client;
        let settings = part(client, "AdvancedSettings9")?;

        put(client, "Server", BSTR::from(&to.address))?;
        put(&settings, "RDPPort", i32::from(to.port))?;
        let (domain, user) = to.user.split_once('\\').unwrap_or(("", &to.user));
        put(client, "Domain", BSTR::from(domain))?;
        put(client, "UserName", BSTR::from(user))?;

        put(&settings, "AuthenticationLevel", ASK_ABOUT_STRANGERS)?;
        put(&settings, "EnableCredSspSupport", true)?;
        put(&settings, "NegotiateSecurityLayer", true)?;

        put(&settings, "RedirectClipboard", to.clipboard)?;
        for of_mine in [
            "RedirectDrives",
            "RedirectPrinters",
            "RedirectPorts",
            "RedirectSmartCards",
            "RedirectDevices",
            "RedirectPOSDevices",
            "AudioCaptureRedirectionMode",
        ] {
            put(&settings, of_mine, false)?;
        }
        // Pictures of the desktop would stay on the disk here.
        put(&settings, "BitmapPersistence", 0)?;

        put(client, "ColorDepth", 32)?;
        put(client, "DesktopWidth", to.width as i32)?;
        put(client, "DesktopHeight", to.height as i32)?;
        // While the desktop has another size than the window: just after a change, or for good if
        // the server can't change it.
        put(&settings, "SmartSizing", true)?;
        // Also when the window is the larger one.
        let _ = self.extra("EnableZoom", true);

        let title = BSTR::from(&to.title);
        let _ = put(client, "FullScreenTitle", title);
        let _ = put(&settings, "GrabFocusOnConnect", false);
        let _ = put(&settings, "EnableAutoReconnect", true);
        let _ = part(client, "SecuredSettings3")
            .and_then(|s| put(&s, "KeyboardHookMode", KEYS_THERE_IN_FULL_SCREEN));
        let (scale, device) = scales(to.scale);
        let _ = self.extra("DesktopScaleFactor", scale);
        let _ = self.extra("DeviceScaleFactor", device);
        // Since Windows 11 22H2 the keys to get out of the desktop go to the desktop otherwise.
        let _ = self.extra("AllowAxToContainerEvents", true);
        // Pictures from the graphics card don't show in a window that brings its own.
        let _ = self.extra("EnableHardwareMode", false);
        // Where this computer is. Older versions of Windows never tell, and don't know the setting.
        let _ = self.extra("EnableLocationRedirection", false);

        // Lux asks, and counts how often. Windows would go on asking, and offer to keep the password.
        let asks: IMsRdpClientNonScriptable5 = client.cast()?;
        // SAFETY: plain calls to a live object.
        unsafe {
            asks.put_AllowPromptingForCredentials(false.into()).ok()?;
            asks.put_AllowCredentialSaving(false.into()).ok()?;
        }

        self.password(&to.password)?;
        invoke(client, "Connect", DISPATCH_METHOD, &mut []).map(drop)
    }

    fn extra(&self, name: &str, value: impl Into<VARIANT>) -> Result<()> {
        let settings: IMsRdpExtendedSettings = self.client.cast()?;
        let (name, value) = (BSTR::from(name), value.into());
        // SAFETY: both outlive the call, which copies them.
        unsafe { settings.put_Property(name.as_ptr(), &value).ok() }
    }

    fn password(&self, password: &str) -> Result<()> {
        let secret: Zeroizing<Vec<u16>> = Zeroizing::new(password.encode_utf16().collect());
        let given = BSTR::from_wide(&secret);
        let client: IMsRdpClientNonScriptable = self.client.cast()?;
        // SAFETY: the text outlives the call, which copies it. It is ours, so it can be wiped.
        unsafe {
            let result = client.put_ClearTextPassword(given.as_ptr()).ok();
            let letters = given.as_ptr().cast_mut();
            for at in 0..given.len() {
                letters.add(at).write_volatile(0);
            }
            result
        }
    }

    /// Has the desktop take another size, in pixels, at a scale in percent. It can't for the first
    /// seconds, nor on a server before Windows 8.1.
    pub fn resize(&self, width: u32, height: u32, scale: u32) -> Result<()> {
        let (scale, device) = scales(scale);
        let mut values = [width, height, width, height, 0, scale, device].map(VARIANT::from);
        let name = "UpdateSessionDisplaySettings";
        invoke(&self.client, name, DISPATCH_METHOD, &mut values).map(drop)
    }

    /// Puts it into the middle of its window, as large as goes with a desktop of this size. What is
    /// left has the window's own colour. The control would show a grey one there.
    pub fn fit(&self, desktop: (u32, u32)) {
        let room = room(self.hosted.window);
        self.hosted.fit(middle(room, desktop));
    }

    /// Connects again on its own, with another size. For servers that can't change it otherwise.
    /// False when it does not.
    pub fn connect_as(&self, width: u32, height: u32) -> bool {
        const BLOCKED: i32 = 1;
        let mut values = [width, height].map(VARIANT::from);
        let done = invoke(&self.client, "Reconnect", DISPATCH_METHOD, &mut values);
        done.is_ok_and(|how| number(&how) != Some(BLOCKED))
    }

    /// False also while it is still connecting, or again.
    pub fn is_connected(&self) -> bool {
        const YES: i32 = 1;
        get(&self.client, "Connected").is_ok_and(|c| number(&c) == Some(YES))
    }

    pub fn focus(&self) {
        self.hosted.focus();
    }

    pub fn full_screen(&self) -> Result<()> {
        put(&self.client, "FullScreen", true)
    }

    /// Ctrl+Alt+Delete, as keys that go down and up again.
    pub fn delete(&self) -> Result<()> {
        // As in the message for a key: its scan code from bit 16, and bit 24 for the keys that
        // later keyboards added.
        const KEYS: [i32; 3] = [0x1d << 16, 0x38 << 16, 0x53 << 16 | 1 << 24];
        const LET_GO: i32 = (3u32 << 30) as i32;
        let [ctrl, alt, delete] = KEYS;
        let keys = [
            ctrl,
            alt,
            delete,
            delete | LET_GO,
            alt | LET_GO,
            ctrl | LET_GO,
        ];
        let up = [false, false, false, true, true, true].map(VARIANT_BOOL::from);
        let client: IMsRdpClientNonScriptable = self.client.cast()?;
        // SAFETY: both lists are as long as it is told.
        unsafe {
            client
                .SendKeys(keys.len() as i32, up.as_ptr(), keys.as_ptr())
                .ok()
        }
    }

    /// Says goodbye. True when an event will tell that it is over.
    pub fn disconnect(&self) -> bool {
        let connected = get(&self.client, "Connected").ok();
        connected.is_some_and(|c| number(&c) != Some(0))
            && invoke(&self.client, "Disconnect", DISPATCH_METHOD, &mut []).is_ok()
    }

    /// What Windows says about the number that came with the end.
    pub fn explain(&self, code: u32) -> Option<String> {
        let more = get(&self.client, "ExtendedDisconnectReason").ok()?;
        let more = number(&more).unwrap_or(0) as u32;
        let mut values = [code, more].map(VARIANT::from);
        let name = "GetErrorDescription";
        let said = invoke(&self.client, name, DISPATCH_METHOD, &mut values);
        let words = words(&said.ok()?)?;
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        (!words.is_empty()).then_some(words)
    }
}

/// The largest part of `room` in the shape of `desktop`. One that is off by a dot or two is not
/// stretched for it, which would only blur it.
fn middle(room: RECT, (width, height): (u32, u32)) -> RECT {
    const CLOSE: i64 = 2;
    let (w, h) = (i64::from(width).max(1), i64::from(height).max(1));
    let (all_w, all_h) = (
        i64::from(room.right - room.left).max(0),
        i64::from(room.bottom - room.top).max(0),
    );
    let (w, h) = if (0..=CLOSE).contains(&(all_w - w)) && (0..=CLOSE).contains(&(all_h - h)) {
        (w, h)
    } else if all_w * h <= all_h * w {
        (all_w, all_w * h / w)
    } else {
        (all_h * w / h, all_h)
    };
    let left = room.left + ((all_w - w) / 2) as i32;
    let top = room.top + ((all_h - h) / 2) as i32;
    RECT {
        left,
        top,
        right: left + w.max(1) as i32,
        bottom: top + h.max(1) as i32,
    }
}

/// A scale in percent as servers take it: any for the desktop, and one of three for apps.
fn scales(percent: u32) -> (u32, u32) {
    let device = match percent {
        0..120 => 100,
        120..160 => 140,
        _ => 180,
    };
    (percent.clamp(100, 500), device)
}

/// With the control that is in this Windows.
#[cfg(test)]
mod tests {
    use windows::Win32::System::Ole::OleInitialize;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn a_desktop_is_in_the_middle_and_keeps_its_shape() {
        let room = |right, bottom| RECT {
            right,
            bottom,
            ..Default::default()
        };
        let at = |r: RECT| (r.left, r.top, r.right, r.bottom);
        assert_eq!(at(middle(room(800, 600), (800, 600))), (0, 0, 800, 600));
        // One dot more is no reason to blur it.
        assert_eq!(at(middle(room(801, 600), (800, 600))), (0, 0, 800, 600));
        assert_eq!(at(middle(room(2000, 600), (800, 600))), (600, 0, 1400, 600));
        assert_eq!(at(middle(room(400, 600), (800, 600))), (0, 150, 400, 450));
        assert_eq!(sizes_of(pair(1504, 960)), (1504, 960));
    }

    #[test]
    fn the_control_takes_every_setting() {
        // SAFETY: a hidden window of this thread, which outlives the control in it.
        let window = unsafe {
            OleInitialize(None).unwrap();
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("Static"),
                w!("test"),
                WS_POPUP,
                0,
                0,
                640,
                480,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let control = Control::new(window, 0x8000).unwrap();
        let library = Library::open().unwrap();
        for (name, number) in [
            ("OnConnected", events::CONNECTED),
            ("OnLoginComplete", events::SIGNED_IN),
            ("OnDisconnected", events::DISCONNECTED),
            ("OnFatalError", events::FATAL),
        ] {
            assert_eq!(library.event(name), Some(number), "{name}");
        }
        assert!(control.released.is_some());

        let to = Connect {
            address: "127.0.0.2".into(),
            // Nobody listens there.
            port: 9,
            width: 640,
            height: 480,
            scale: 150,
            user: r"WORK\anna".into(),
            password: "secret".to_owned().into(),
            ..Connect::default()
        };
        control.connect(&to).unwrap();
        let settings = part(&control.client, "AdvancedSettings9").unwrap();
        let number = |of: &IDispatch, name: &str| super::number(&get(of, name).unwrap()).unwrap();
        assert_eq!(number(&settings, "AuthenticationLevel"), 2);
        assert_eq!(number(&settings, "EnableCredSspSupport"), 1);
        for off in [
            "RedirectClipboard",
            "RedirectDrives",
            "RedirectPrinters",
            "RedirectPorts",
            "RedirectSmartCards",
            "RedirectDevices",
            "RedirectPOSDevices",
            "AudioCaptureRedirectionMode",
            "BitmapPersistence",
        ] {
            assert_eq!(number(&settings, off), 0, "{off}");
        }
        for (name, value) in [("Domain", "WORK"), ("UserName", "anna")] {
            let got = words(&get(&control.client, name).unwrap());
            assert_eq!(got.as_deref(), Some(value));
        }
        for (name, value) in [("DesktopScaleFactor", 150), ("DeviceScaleFactor", 140)] {
            let (name, mut got) = (BSTR::from(name), VARIANT::default());
            let extended: IMsRdpExtendedSettings = control.client.cast().unwrap();
            // SAFETY: there is room for the answer.
            unsafe { extended.get_Property(name.as_ptr(), &mut got).unwrap() };
            assert_eq!(super::number(&got), Some(value));
        }
        let asks: IMsRdpClientNonScriptable5 = control.client.cast().unwrap();
        let (mut asked, mut kept) = (VARIANT_BOOL(1), VARIANT_BOOL(1));
        // SAFETY: there is room for the answers.
        unsafe {
            asks.get_AllowPromptingForCredentials(&mut asked).unwrap();
            asks.get_AllowCredentialSaving(&mut kept).unwrap();
        }
        assert_eq!((asked.0, kept.0), (0, 0));
        // Without a desktop there is nothing to resize, and that is no crash.
        assert!(control.resize(800, 600, 100).is_err());
        assert!(control.explain(516).is_some());
        control.disconnect();
        drop(control);
        // SAFETY: nothing uses it any more.
        unsafe { DestroyWindow(window).unwrap() };
    }

    #[test]
    fn scales_are_what_servers_take() {
        assert_eq!(scales(100), (100, 100));
        assert_eq!(scales(125), (125, 140));
        assert_eq!(scales(200), (200, 180));
        assert_eq!(scales(0), (100, 100));
    }
}
