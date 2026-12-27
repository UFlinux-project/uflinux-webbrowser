#!/usr/bin/env bash
# Chromium 160 needs Crubit in both directions for the network service.
# Link the host generator against Alpine's shared LLVM and Clang libraries.
set -e
crubit="${srcdir:?}/crubit-${_crubit:?}"
export CLANG_INCLUDE_PATH=/usr/lib/llvm23/include
export CLANG_LIB_STATIC_PATH=/usr/lib/llvm23/lib
export CXXFLAGS="$CXXFLAGS -DCRUBIT_LLVM_DEV_DATE=20260701"
sed -i '/let (clang_lib_dirs, mut libs) =$/,+1c\    let clang_lib_dirs = paths::get_env_paths("CLANG_LIB_STATIC_PATH"); let mut libs = vec![OsString::from("clang-cpp"), OsString::from("LLVM")];' "$crubit/cargo/build/clang.rs"
sed -i 's/clang::ASTContext::isPFPField(field_decl)/field_decl->getASTContext().isPFPField(field_decl)/; s/clang::ASTContext::isPFPField(field)/field->getASTContext().isPFPField(field)/' "$crubit/rs_bindings_from_cc/importers/function.cc"
sed -i '/llvm::DenseMap</s/\([a-z_]\);$/\1{};/' "$crubit/rs_bindings_from_cc/cmdline.h"
sed -i '/llvm::DenseMap</s/ = //; /virtual_headers_contents_for_testing =$/s/ =$/ /' "$crubit/rs_bindings_from_cc/ir_from_cc.h"
sed -i 's/virtual_headers_contents_for_testing = {}/virtual_headers_contents_for_testing = llvm::DenseMap<HeaderName, std::string>{}/' "$crubit/rs_bindings_from_cc/generate_bindings_and_metadata.h"
sed -i 's/comment_options.RetainCommentsFromSystemHeaders/false/' "$crubit/rs_bindings_from_cc/importer.cc"
sed -i 's/isCXX11ConstantExpr(ast_context, value)/isCXX11ConstantExpr(ast_context, \&value)/' "$crubit/rs_bindings_from_cc/macro_constants.cc"
# Stable Alpine rustfmt supports the initial format pass. Keep its output
# when the optional retry would need nightly-only --file-lines.
sed -i 's/if file_lines.is_empty()/if cfg!(target_env = "musl") || file_lines.is_empty()/' "$crubit/common/token_stream_printer.rs"
cargo build --manifest-path "$crubit/Cargo.toml" --locked --release -j "${JOBS:-6}" \
    -p cc_bindings_from_rs -p rs_bindings_from_cc --bin cc_bindings_from_rs --bin rs_bindings_from_cc
cp "$crubit"/target/release/{cc_bindings_from_rs,rs_bindings_from_cc} third_party/rust-toolchain/bin/
support=third_party/rust-toolchain/lib/third_party/crubit
mkdir -p "$support"
cp -R "$crubit"/{BUILD.gn,LICENSE,crubit.gni,support} "$support/"
