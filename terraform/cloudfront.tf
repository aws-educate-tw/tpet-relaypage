variable "custom_domain" {
  description = "Optional lowercase viewer hostname. Omit to keep the HTTP API endpoint."
  type        = string
  default     = null

  validation {
    condition = var.custom_domain == null ? true : (
      length(var.custom_domain) <= 253 &&
      can(regex("^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?[.])+[a-z]([a-z0-9-]{0,61}[a-z0-9])?$", var.custom_domain))
    )
    error_message = "Use a DNS hostname without a scheme, wildcard, port, path or trailing dot."
  }
}

variable "cloudfront_certificate_arn" {
  description = "Issued ACM certificate in us-east-1 covering the custom hostname."
  type        = string
  default     = null

  validation {
    condition = var.custom_domain == null ? var.cloudfront_certificate_arn == null : can(
      regex("^arn:aws:acm:us-east-1:[0-9]{12}:certificate/[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$", var.cloudfront_certificate_arn)
    )
    error_message = "Supply the us-east-1 ACM certificate ARN together with custom_domain."
  }
}

variable "stage_custom_domain" {
  description = "Provision TLS and DNS while keeping the original viewer URL and login callback."
  type        = bool
  default     = false
  nullable    = false
}

locals {
  use_domain    = var.custom_domain != null && !var.stage_custom_domain
  viewer_origin = local.use_domain ? "https://${var.custom_domain}" : aws_apigatewayv2_api.viewer.api_endpoint
}

data "aws_cloudfront_cache_policy" "disabled" {
  count = var.custom_domain == null ? 0 : 1
  name  = "Managed-CachingDisabled"
}

data "aws_cloudfront_origin_request_policy" "gateway" {
  count = var.custom_domain == null ? 0 : 1
  name  = "Managed-AllViewerExceptHostHeader"
}

resource "aws_cloudfront_distribution" "viewer" {
  count           = var.custom_domain == null ? 0 : 1
  enabled         = true
  is_ipv6_enabled = true
  aliases         = [var.custom_domain]

  origin {
    origin_id   = "gateway"
    domain_name = trimprefix(aws_apigatewayv2_api.viewer.api_endpoint, "https://")
    custom_origin_config {
      http_port              = 80
      https_port             = 443
      origin_protocol_policy = "https-only"
      origin_ssl_protocols   = ["TLSv1.2"]
    }
    # Routing hint only. The gateway authorizes every request independently.
    custom_header {
      name  = "X-Relaypage-Edge"
      value = "1"
    }
  }

  default_cache_behavior {
    target_origin_id         = "gateway"
    viewer_protocol_policy   = "https-only"
    allowed_methods          = ["DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT"]
    cached_methods           = ["GET", "HEAD"]
    cache_policy_id          = data.aws_cloudfront_cache_policy.disabled[0].id
    origin_request_policy_id = data.aws_cloudfront_origin_request_policy.gateway[0].id
  }

  dynamic "custom_error_response" {
    for_each = [400, 403, 404, 405, 414, 416, 500, 501, 502, 503, 504]
    content {
      error_code            = custom_error_response.value
      error_caching_min_ttl = 0
    }
  }

  restrictions {
    geo_restriction { restriction_type = "none" }
  }
  viewer_certificate {
    acm_certificate_arn      = var.cloudfront_certificate_arn
    ssl_support_method       = "sni-only"
    minimum_protocol_version = "TLSv1.2_2025"
  }
}
