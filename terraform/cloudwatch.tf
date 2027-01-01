resource "aws_cloudwatch_log_group" "function" {
  for_each          = toset(["gateway", "cleanup"])
  name              = "/aws/lambda/${local.name}-${each.key}"
  retention_in_days = 7
}
