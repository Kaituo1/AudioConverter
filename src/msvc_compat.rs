//! GNU 工具链静态链接 WebView2LoaderStatic.lib 时，MSVC CRT 的几个内部符号
//! （栈保护 cookie、C++ 线程安全静态初始化）在 MinGW 里不存在，这里给出最小实现。
//! 它们只被 WebView2Loader 静态库引用，不影响程序自身的逻辑。

#[no_mangle]
#[used]
pub static mut __security_cookie: usize = 0x2B99_A17F_5C0D_E3A1;

#[no_mangle]
pub extern "C" fn __security_check_cookie(_cookie: usize) {}

#[no_mangle]
#[used]
pub static mut _Init_thread_epoch: i32 = 0;

#[no_mangle]
pub unsafe extern "C" fn _Init_thread_header(state: *mut i32) {
    if !state.is_null() && *state == -1 {
        *state = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn _Init_thread_footer(state: *mut i32) {
    if !state.is_null() {
        *state = -2;
    }
}

// WebView2LoaderStatic.lib 是用 MSVC C++ 编译的，还引用了 std::nothrow 与
// operator new/delete(nothrow)。这里用 Rust 分配器给出等价实现。

#[export_name = "?nothrow@std@@3Unothrow_t@1@B"]
#[used]
pub static mut MSVC_NOTHROW: u8 = 0;

#[export_name = "??2@YAPEAX_KAEBUnothrow_t@std@@@Z"]
pub extern "C" fn msvc_nothrow_new(size: usize, _nothrow: *const u8) -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(size.max(1), 16).unwrap();
    unsafe { std::alloc::alloc(layout) }
}

#[export_name = "??3@YAXPEAX_K@Z"]
pub unsafe extern "C" fn msvc_delete(ptr: *mut u8, size: usize) {
    if !ptr.is_null() {
        let layout = std::alloc::Layout::from_size_align(size.max(1), 16).unwrap();
        std::alloc::dealloc(ptr, layout);
    }
}
