variable "route53_zone_name" {
  description = "Existing public hosted zone. Omit to manage DNS externally."
  type        = string
  default     = null

  validation {
    condition = var.route53_zone_name == null ? true : (
      var.custom_domain == null ? false : (
        var.custom_domain == var.route53_zone_name || endswith(var.custom_domain, ".${var.route53_zone_name}")
      )
    )
    error_message = "The public zone must contain custom_domain. Omit the trailing dot."
  }
}

data "aws_route53_zone" "viewer" {
  count        = var.route53_zone_name == null ? 0 : 1
  name         = var.route53_zone_name
  private_zone = false
}

resource "aws_route53_record" "viewer" {
  for_each        = var.route53_zone_name == null ? toset([]) : toset(["A", "AAAA"])
  zone_id         = data.aws_route53_zone.viewer[0].zone_id
  name            = var.custom_domain
  type            = each.key
  allow_overwrite = false

  alias {
    name                   = aws_cloudfront_distribution.viewer[0].domain_name
    zone_id                = aws_cloudfront_distribution.viewer[0].hosted_zone_id
    evaluate_target_health = false
  }
}
