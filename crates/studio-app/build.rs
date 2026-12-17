fn main() {
    // tauri-build 는 아이콘 파일을 지켜보지 않는다. 이 줄이 없으면 아이콘을 바꿔도
    // 실행 파일에 예전 아이콘이 그대로 남는다.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=../../scripts/install-streamlabs.ps1");
    tauri_build::build()
}
