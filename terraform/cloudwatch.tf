resource "aws_cloudwatch_log_group" "function" {
  for_each          = toset(local.function_names)
  name              = "/aws/lambda/${local.name}-${each.key}"
  retention_in_days = 7
}
