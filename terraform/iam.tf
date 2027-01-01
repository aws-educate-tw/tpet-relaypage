resource "aws_iam_role" "function" {
  for_each = aws_cloudwatch_log_group.function
  name     = "${local.name}-${var.aws_region}-${each.key}"

  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "lambda.amazonaws.com" }
      Action    = "sts:AssumeRole"
    }]
  })
}

resource "aws_iam_role_policy" "logs" {
  for_each = aws_iam_role.function
  name     = "write-own-logs"
  role     = each.value.id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = ["logs:CreateLogStream", "logs:PutLogEvents"]
      Resource = "${aws_cloudwatch_log_group.function[each.key].arn}:*"
    }]
  })
}

resource "aws_iam_role_policy" "gateway" {
  name = "publish-and-view"
  role = aws_iam_role.function["gateway"].id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        # HEAD on a missing key returns 404 only with ListBucket.
        Effect   = "Allow"
        Action   = "s3:ListBucket"
        Resource = aws_s3_bucket.content.arn
      },
      {
        Effect   = "Allow"
        Action   = ["s3:GetObject", "s3:PutObject"]
        Resource = ["${aws_s3_bucket.content.arn}/stage/*", "${aws_s3_bucket.content.arn}/live/*"]
      },
      {
        Effect   = "Allow"
        Action   = "s3:DeleteObject"
        Resource = "${aws_s3_bucket.content.arn}/stage/*"
      }
    ]
  })
}

resource "aws_iam_role_policy" "cleanup" {
  name = "retire-expired-objects"
  role = aws_iam_role.function["cleanup"].id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect    = "Allow"
        Action    = "s3:ListBucket"
        Resource  = aws_s3_bucket.content.arn
        Condition = { StringEquals = { "s3:prefix" = "live/" } }
      },
      {
        Effect   = "Allow"
        Action   = "s3:GetObject"
        Resource = "${aws_s3_bucket.content.arn}/live/*"
      },
      {
        Effect   = "Allow"
        Action   = "s3:PutObject"
        Resource = "${aws_s3_bucket.content.arn}/archive/*"
      },
      {
        Effect   = "Allow"
        Action   = "s3:DeleteObject"
        Resource = ["${aws_s3_bucket.content.arn}/live/*", "${aws_s3_bucket.content.arn}/stage/*"]
      }
    ]
  })
}
