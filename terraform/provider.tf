terraform {
  required_version = "= 1.17.3"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "= 6.75.0"
    }
    docker = {
      source  = "kreuzwerker/docker"
      version = "= 4.7.0"
    }
  }
}

provider "aws" {
  region = var.aws_region

  default_tags {
    tags = {
      Project     = "TPET Artifact Publisher"
      Service     = "artifact-publisher"
      Environment = var.environment
      Repository  = "aws-educate-tw/tpet-artifact-publisher"
      ManagedBy   = "terraform"
    }
  }
}

ephemeral "aws_ecr_authorization_token" "push" {}

provider "docker" {
  registry_auth {
    address  = ephemeral.aws_ecr_authorization_token.push.proxy_endpoint
    username = ephemeral.aws_ecr_authorization_token.push.user_name
    password = ephemeral.aws_ecr_authorization_token.push.password
  }
}

locals {
  name = "relaypage-${var.environment}"
}
