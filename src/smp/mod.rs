mod client;
mod crypto;
mod parser;
mod info;
mod config;
mod credential;

pub use client::{
    make_client, get_intercept_url, do_status, do_login, do_logout, AuthStatus, StatusKey, LoginParams, LoginResult, LogoutResult, DEFAULT_PORTAL,
    prepare_login, submit_login, submit_login_with_fallbacks, fetch_captcha, LoginPrepared,
};

pub use config::{
    SmpConfig, load_config, save_config, DEFAULT_LAN_UPDATE_URL,
    DEFAULT_UPDATE_INTERVAL_MINUTES, MIN_UPDATE_INTERVAL_MINUTES, MAX_UPDATE_INTERVAL_MINUTES,
};

pub use credential::{
    load_password, save_password, delete_password,
};

pub use crypto::{
    SecretFormat
};