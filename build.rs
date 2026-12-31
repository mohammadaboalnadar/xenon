use anyhow::Result;
use self_update::backends::github::Update;
use std::{env, fs::File, path::PathBuf};

fn main() -> Result<()> {
	let out_path = PathBuf::from(env::var("OUT_DIR")?).join("Xenon.rbxm");

	if !cfg!(feature = "plugin") {
		File::create(out_path)?;
		return Ok(());
	}

	let mut builder = Update::configure();

	if let Ok(token) = env::var("GITHUB_TOKEN") {
		builder.auth_token(&token);
	} else {
		println!("cargo:warning=GITHUB_TOKEN not set, rate limits may apply!")
	}

	builder
		.repo_owner("mohammadaboalnadar")
		.repo_name("xenon-roblox")
		.bin_name("Xenon.rbxm")
		.bin_install_path(&out_path)
		.target("");

	if let Err(err) = builder.build().and_then(|u| u.download()) {
		println!(
			"cargo:warning=Could not bundle Xenon.rbxm from GitHub ({err}); runtime `xenon plugin` will download it directly."
		);
		File::create(out_path)?;
	}

	Ok(())
}
