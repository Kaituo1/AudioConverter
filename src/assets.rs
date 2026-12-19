//! 将 web/ 目录的界面资源编译进 exe：CSS/JS 内联，图片转 data URI。
//! 发布版因此只需要一个 exe，不再依赖同级 web/ 文件夹或外部 DLL。

pub const LOGO_PNG: &[u8] = include_bytes!("../web/assets/logo.png");

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLE_CSS: &str = include_str!("../web/style.css");
const ALIPAY_JPG: &[u8] = include_bytes!("../web/assets/支付宝.jpg");
const WECHAT_PNG: &[u8] = include_bytes!("../web/assets/微信.png");

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{};base64,{}", mime, base64(bytes))
}

/// 返回完整的、自包含的 HTML 页面。
pub fn html() -> String {
    let mut page = INDEX_HTML.to_string();
    page = page.replace(
        "<link rel=\"stylesheet\" href=\"style.css\">",
        &format!("<style>{}</style>", STYLE_CSS),
    );
    page = page.replace(
        "<script src=\"app.js\"></script>",
        &format!("<script>{}</script>", APP_JS),
    );
    page = page.replace(
        "assets/logo.png",
        &data_uri("image/png", LOGO_PNG),
    );
    page = page.replace(
        "assets/支付宝.jpg",
        &data_uri("image/jpeg", ALIPAY_JPG),
    );
    page = page.replace(
        "assets/微信.png",
        &data_uri("image/png", WECHAT_PNG),
    );
    page
}
