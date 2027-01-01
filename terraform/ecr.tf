resource "aws_ecr_repository" "runtime" {
  name                 = local.name
  image_tag_mutability = "IMMUTABLE"
  encryption_configuration { encryption_type = "AES256" }
  image_scanning_configuration { scan_on_push = true }
}

resource "aws_ecr_repository_policy" "runtime" {
  repository = aws_ecr_repository.runtime.name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Sid       = "LambdaECRImageRetrievalPolicy"
      Effect    = "Allow"
      Principal = { Service = "lambda.amazonaws.com" }
      Action    = ["ecr:BatchGetImage", "ecr:GetDownloadUrlForLayer"]
      Condition = {
        ArnEquals = {
          "aws:SourceArn" = [for role in ["gateway", "cleanup"] :
            "arn:aws:lambda:${var.aws_region}:${aws_ecr_repository.runtime.registry_id}:function:${local.name}-${role}-image"
          ]
        }
      }
    }]
  })
}

locals {
  architecture = "arm64"
  root         = abspath("${path.module}/..")
  inputs = setunion(
    ["Cargo.toml", "Cargo.lock", "Dockerfile", ".dockerignore"],
    fileset(local.root, "src/**/*.{rs,html}")
  )
  source_hash = sha256(jsonencode({ for name in local.inputs : name => filesha256("${local.root}/${name}") }))
  image_uri   = "${aws_ecr_repository.runtime.repository_url}@${docker_registry_image.runtime.sha256_digest}"
}

# A reverted source tree must also get a fresh immutable tag.
resource "terraform_data" "release" {
  triggers_replace = local.source_hash
}

resource "docker_image" "runtime" {
  name     = "${aws_ecr_repository.runtime.repository_url}:${terraform_data.release.id}"
  triggers = { source = local.source_hash }
  build {
    context    = local.root
    platform   = "linux/${local.architecture}"
    provenance = "false"
  }
}

resource "docker_registry_image" "runtime" {
  name          = docker_image.runtime.name
  triggers      = { source = local.source_hash }
  keep_remotely = true
  lifecycle {
    postcondition {
      condition     = can(regex("^sha256:[0-9a-f]{64}$", self.sha256_digest))
      error_message = "The registry must return an immutable SHA-256 digest."
    }
  }
}
