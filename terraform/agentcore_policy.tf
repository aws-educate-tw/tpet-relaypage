# The existing JWT authorizer enforces the member group. Bind each call to
# the current principal and the trusted client. Lambda verifies the signed
# host request and enforces ownership and public publishing separately.
locals {
  relaypage_access = local.register_tools ? {
    member = {
      tools = [for name in keys(local.relaypage_tools) : name if name != "list_artifacts"]
      test  = "principal.id != \"\""
    }
    admin = {
      tools = ["list_artifacts"]
      test  = length(var.agentcore.admins) == 0 ? "" : "${jsonencode(sort(tolist(var.agentcore.admins)))}.contains(principal.id)"
    }
  } : {}

  relaypage_scope = {
    for level, group in local.relaypage_access : level => {
      actions = join(", ", [for name in group.tools : "AgentCore::Action::\"Relaypage___${name}\""])
      guard   = group.test == "" ? "" : <<-CEDAR
        {
          principal.hasTag("client_id") &&
          principal.getTag("client_id") == ${jsonencode(var.agentcore.client_id)} &&
          context.input has actor_sub &&
          context.input.actor_sub == principal.id &&
          ${group.test}
        }
      CEDAR
    }
  }
}

# Do not let a broader existing permit authorize a mismatched caller.
# A deployment without administrators denies list_artifacts unconditionally.
resource "aws_bedrockagentcore_policy" "relaypage_guard" {
  for_each         = local.relaypage_scope
  name             = "relaypage_${replace(var.environment, "-", "_")}_guard_${each.key}"
  policy_engine_id = var.agentcore.policy_engine_id
  validation_mode  = "FAIL_ON_ANY_FINDINGS"
  definition {
    cedar {
      statement = <<-CEDAR
        forbid(principal is AgentCore::OAuthUser, action in [${each.value.actions}],
          resource == AgentCore::Gateway::${jsonencode(var.agentcore.gateway_arn)})
        ${each.value.guard == "" ? "" : "unless ${each.value.guard}"};
      CEDAR
    }
  }
  depends_on = [aws_bedrockagentcore_gateway_target.relaypage]
}

resource "aws_bedrockagentcore_policy" "relaypage_permit" {
  for_each         = { for level, scope in local.relaypage_scope : level => scope if scope.guard != "" }
  name             = "relaypage_${replace(var.environment, "-", "_")}_permit_${each.key}"
  policy_engine_id = var.agentcore.policy_engine_id
  validation_mode  = "FAIL_ON_ANY_FINDINGS"
  definition {
    cedar {
      statement = <<-CEDAR
        permit(principal is AgentCore::OAuthUser, action in [${each.value.actions}],
          resource == AgentCore::Gateway::${jsonencode(var.agentcore.gateway_arn)})
        when ${each.value.guard};
      CEDAR
    }
  }
  depends_on = [aws_bedrockagentcore_policy.relaypage_guard]
}
