//! ビルドの前に動く(段階1a-4)。`assets/otosata.rc`(アイコンとマニフェスト)を RC.EXE で固めて、exe に入れる。
//! RC.EXE が見つからなければビルドを止める(マニフェストが無いと、ツールチップが古いコモンコントロールで動く)。

fn main() {
    for f in [
        "assets/otosata.rc",
        "assets/otosata.ico",
        "assets/otosata.exe.manifest",
    ] {
        println!("cargo:rerun-if-changed={f}");
    }
    embed_resource::compile("assets/otosata.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
