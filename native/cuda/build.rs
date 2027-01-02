use std::{env, path::PathBuf, process::Command};

fn main() {
    for unit in [
        "channel",
        "channel_common",
        "channel_filter",
        "channel_transport",
        "channel_measure",
        "channel_pressure",
        "channel_viscosity",
    ] {
        println!("cargo:rerun-if-changed=src/{unit}.cuh");
    }
    println!("cargo:rerun-if-changed=src/jacobi_pcg.cu");
    println!("cargo:rerun-if-changed=src/multigrid.cuh");
    println!("cargo:rerun-if-changed=src/correction.cuh");
    println!("cargo:rerun-if-changed=src/cut_strain.cuh");
    println!("cargo:rerun-if-changed=src/cut_momentum.cuh");
    println!("cargo:rerun-if-changed=src/sweep.cuh");
    println!("cargo:rerun-if-changed=src/flow.cuh");
    println!("cargo:rerun-if-changed=src/flow_surface.cuh");
    println!("cargo:rerun-if-changed=src/flow_moving.cuh");
    println!("cargo:rerun-if-changed=src/flow_floating.cuh");
    println!("cargo:rerun-if-changed=src/flow_sea.cuh");
    println!("cargo:rerun-if-changed=src/cut_phase.cuh");
    println!("cargo:rerun-if-changed=src/cut_projection.cuh");
    for variable in ["RHEON_NVCC", "RHEON_CUDA_HOST_CXX", "RHEON_CUDA_LIB_DIR"] {
        println!("cargo:rerun-if-env-changed={variable}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build output"));
    let compiler = env::var_os("RHEON_NVCC").unwrap_or_else(|| "nvcc".into());
    let mut nvcc = Command::new(compiler);
    if let Some(host) = env::var_os("RHEON_CUDA_HOST_CXX") {
        nvcc.arg("-ccbin").arg(host);
    }
    let status = nvcc
        .args([
            "--lib",
            "-std=c++17",
            "--fmad=false",
            "-Xcompiler=-fPIC",
            "-gencode=arch=compute_75,code=compute_75",
            "src/jacobi_pcg.cu",
            "-o",
        ])
        .arg(out.join("librheon_cuda_pcg.a"))
        .status()
        .expect("the cuda feature requires the NVIDIA CUDA Toolkit compiler (nvcc)");
    assert!(
        status.success(),
        "nvcc failed to build Rheon's CUDA kernels"
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    if let Some(dir) = env::var_os("RHEON_CUDA_LIB_DIR") {
        println!(
            "cargo:rustc-link-search=native={}",
            PathBuf::from(dir).display()
        );
    }
    for library in [
        "static=rheon_cuda_pcg",
        "dylib=cublas",
        "dylib=cufft",
        "dylib=cudart",
        "dylib=stdc++",
    ] {
        println!("cargo:rustc-link-lib={library}");
    }
}
