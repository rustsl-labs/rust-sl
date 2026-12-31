//! RemoteProcedureCalls.cs and NetworkBehaviour.cs.
use crate::stable_hash;

/// Pass the weaver's complete signature, including return type, declaring
/// type, method name and comma-separated parameter types.
pub const fn function_hash(function_full_name: &str) -> u16 {
    stable_hash(function_full_name) as u16
}

#[test]
fn generated_animator_rpc() {
    let name =
        "System.Void Mirror.NetworkAnimator::RpcOnAnimationParametersClientMessage(System.Byte[])";
    assert_eq!(stable_hash(name), 123865504);
    assert_eq!(function_hash(name), 2464);
}
