variable "aws_region" {
  description = "Commercial AWS Region for the API, functions and storage."
  type        = string
  nullable    = false
}

variable "environment" {
  type     = string
  nullable = false

  validation {
    condition     = can(regex("^[a-z][a-z0-9-]{0,15}$", var.environment))
    error_message = "Choose an environment of 1-16 lowercase letters, digits or hyphens starting with a letter."
  }
}

variable "issuer" {
  description = "Exact ID token issuer of an existing Cognito user pool."
  type        = string
  nullable    = false

  validation {
    condition     = can(regex("^https://cognito-idp[.][a-z0-9-]+[.]amazonaws[.]com/[a-z0-9-]+_[A-Za-z0-9]+$", var.issuer))
    error_message = "Supply the HTTPS Cognito user pool issuer without a trailing slash."
  }
}

variable "cognito_domain" {
  description = "HTTPS origin of Cognito managed login."
  type        = string
  nullable    = false

  validation {
    condition     = can(regex("^https://[a-z0-9-]+([.][a-z0-9-]+)+$", var.cognito_domain))
    error_message = "Use an HTTPS hostname without credentials, path, query or trailing slash."
  }
}

variable "client_id" {
  description = "Public authorization code app client with PKCE."
  type        = string
  nullable    = false

  validation {
    condition     = can(regex("^[A-Za-z0-9]+$", var.client_id))
    error_message = "Supply the public Cognito app client ID."
  }
}

variable "group" {
  description = "Cognito group required for every private link. Empty admits any authenticated user of this pool."
  type        = string
  nullable    = false

  validation {
    condition     = trimspace(var.group) == var.group
    error_message = "Remove whitespace around the group name."
  }
}

variable "publishers" {
  description = "Lowercase SHA-256 digests of independent random publisher tokens. True grants public publishing when enabled."
  type        = map(bool)
  sensitive   = true
  nullable    = false

  validation {
    condition = length(var.publishers) <= 32 && alltrue([
      for digest, grant in var.publishers : can(regex("^[0-9a-f]{64}$", digest)) && grant != null
    ])
    error_message = "Provide at most 32 lowercase SHA-256 hex digests mapped to boolean grants."
  }
}

variable "public_enabled" {
  description = "Enable anonymous reads and explicitly granted public publishing."
  type        = bool
  default     = false
  nullable    = false
}

variable "media_throttle" {
  description = "Target GET requests per second and burst shared by all video readers."
  type        = object({ rate = number, burst = number })
  default     = { rate = 4, burst = 40 }
  nullable    = false

  validation {
    condition     = try(var.media_throttle.rate > 0 && var.media_throttle.burst >= 1 && var.media_throttle.burst == floor(var.media_throttle.burst), false)
    error_message = "Choose a positive rate and a positive integer burst."
  }
}

variable "archive_retention_days" {
  description = "Expire archive copies after this many days. Null keeps them until manually deleted."
  type        = number
  default     = null

  validation {
    condition     = var.archive_retention_days == null ? true : var.archive_retention_days >= 1 && floor(var.archive_retention_days) == var.archive_retention_days
    error_message = "Choose a positive integer or null."
  }
}

variable "agentcore" {
  description = "A non-null object provisions the catalog and tools runtime. Keep enabled false to block invocations during staging and preserve managed links during suspension."
  default     = null
  type = object({
    enabled          = optional(bool, false)
    gateway_id       = string
    gateway_arn      = string
    role_name        = string
    policy_engine_id = string
    client_id        = string
    workspace        = string
    agent            = string
    public_key       = string
    member_group     = string
    admins           = set(string)
    public_enabled   = optional(bool, false)
  })

  validation {
    condition = var.agentcore == null ? true : try(
      can(regex("^[a-z0-9-]+-[a-z0-9]{10}$", var.agentcore.gateway_id)) &&
      can(regex("^arn:aws:bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:gateway/[a-z0-9-]+$", var.agentcore.gateway_arn)) &&
      endswith(var.agentcore.gateway_arn, "/${var.agentcore.gateway_id}") &&
      can(regex("^[A-Za-z0-9+=,.@_-]{1,64}$", var.agentcore.role_name)) &&
      can(regex("^[A-Za-z][A-Za-z0-9_]{0,47}-[a-z0-9_]{10}$", var.agentcore.policy_engine_id)) &&
      can(regex("^[A-Za-z0-9]{1,128}$", var.agentcore.client_id)) &&
      can(regex("^[a-f0-9]{64}$", var.agentcore.public_key)) &&
      can(regex("^[A-Z0-9]{2,32}$", var.agentcore.workspace)) &&
      can(regex("^[A-Za-z0-9_.-]{1,64}$", var.agentcore.agent)) &&
      length(var.agentcore.member_group) > 0 && length(var.agentcore.member_group) <= 128 &&
      trimspace(var.agentcore.member_group) == var.agentcore.member_group &&
      var.agentcore.member_group == var.group &&
      length(var.agentcore.admins) <= 10 &&
      alltrue([for sub in var.agentcore.admins : can(regex("^[A-Za-z0-9_.:@+-]{1,128}$", sub))]), false
    )
    error_message = "Provide a matching Gateway and ARN, policy engine, role, client, host, public verification key, viewer group matching the Gateway member group and up to ten admin subjects."
  }
}
