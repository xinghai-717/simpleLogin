use simple_login::smp;

fn main() {
    // 可选：传入门户地址，例 cargo run --example probe -- http://192.168.8.206
    let origin = std::env::args().nth(1);

    let url = smp::get_intercept_url();
    let status = smp::do_status(origin.as_deref());
    println!("intercept = {url:?}");
    println!("status = {status:?}")
}
