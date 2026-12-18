variable "tenancy_ocid" { type = string }
variable "compartment_ocid" { type = string }
variable "region" { type = string }
variable "hive_pairing_link" { type = string; default = "" }
variable "vm_shape" { type = string; default = "VM.Standard.A1.Flex" }
variable "ocpus" { type = number; default = 2 }
variable "memory_in_gbs" { type = number; default = 12 }
variable "boot_volume_size_in_gbs" { type = number; default = 100 }
variable "availability_domain_index" { type = number; default = 0 }
variable "ssh_public_key" { type = string; default = "" }

provider "oci" { region = var.region }

data "oci_identity_availability_domains" "ads" { compartment_id = var.tenancy_ocid }
data "oci_core_images" "ubuntu" {
  compartment_id           = var.compartment_ocid
  operating_system         = "Canonical Ubuntu"
  operating_system_version = "24.04"
  shape                    = var.vm_shape
  sort_by                  = "TIMECREATED"
  sort_order               = "DESC"
}

locals {
  ad   = data.oci_identity_availability_domains.ads.availability_domains[var.availability_domain_index % length(data.oci_identity_availability_domains.ads.availability_domains)].name
  pair = trimspace(var.hive_pairing_link)
  ssh  = trimspace(var.ssh_public_key)
  init = <<-EOT
    #!/bin/bash
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq && apt-get install -y -qq curl git ca-certificates
    curl -fsSL "https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-linux-$(uname -m)" -o /usr/local/bin/hive-server
    chmod 755 /usr/local/bin/hive-server
    if [ -n '${replace(local.pair, "'", "'\\''")}' ]; then
      /usr/local/bin/hive-server join '${replace(local.pair, "'", "'\\''")}' oracle-vm
    else
      mkdir -p /var/lib/hive
      printf '[Unit]\nDescription=Hive Server\nAfter=network-online.target\n[Service]\nEnvironment=HIVE_STATE=/var/lib/hive HOME=/var/lib/hive\nExecStart=/usr/local/bin/hive-server run\nRestart=always\nRestartSec=3\n[Install]\nWantedBy=multi-user.target\n' >/etc/systemd/system/hive-server.service
      systemctl daemon-reload && systemctl enable --now hive-server
    fi
  EOT
}

resource "oci_core_vcn" "hive" {
  compartment_id = var.compartment_ocid
  display_name   = "hive-vcn"
  cidr_block     = "10.0.0.0/16"
  dns_label      = "hivevcn"
}
resource "oci_core_internet_gateway" "igw" {
  compartment_id = var.compartment_ocid
  vcn_id         = oci_core_vcn.hive.id
  display_name   = "hive-igw"
  enabled        = true
}
resource "oci_core_route_table" "pub" {
  compartment_id = var.compartment_ocid
  vcn_id         = oci_core_vcn.hive.id
  display_name   = "hive-routes"
  route_rules { network_entity_id = oci_core_internet_gateway.igw.id; destination = "0.0.0.0/0"; destination_type = "CIDR_BLOCK" }
}
resource "oci_core_security_list" "pub" {
  compartment_id = var.compartment_ocid
  vcn_id         = oci_core_vcn.hive.id
  display_name   = "hive-security"
  egress_security_rules { destination = "0.0.0.0/0"; protocol = "all" }
  dynamic "ingress_security_rules" {
    for_each = local.ssh != "" ? [1] : []
    content { source = "0.0.0.0/0"; protocol = "6"; tcp_options { min = 22; max = 22 } }
  }
}
resource "oci_core_subnet" "pub" {
  compartment_id             = var.compartment_ocid
  vcn_id                     = oci_core_vcn.hive.id
  display_name               = "hive-public-subnet"
  cidr_block                 = "10.0.1.0/24"
  route_table_id             = oci_core_route_table.pub.id
  security_list_ids          = [oci_core_security_list.pub.id]
  prohibit_public_ip_on_vnic = false
  dns_label                  = "hivepub"
}
resource "oci_core_instance" "vm" {
  compartment_id      = var.compartment_ocid
  availability_domain = local.ad
  display_name        = "hive-vm"
  shape               = var.vm_shape
  dynamic "shape_config" {
    for_each = endswith(var.vm_shape, ".Flex") ? [1] : []
    content { ocpus = var.ocpus; memory_in_gbs = var.memory_in_gbs }
  }
  source_details {
    source_type             = "image"
    source_id               = data.oci_core_images.ubuntu.images[0].id
    boot_volume_size_in_gbs = var.boot_volume_size_in_gbs
  }
  create_vnic_details { subnet_id = oci_core_subnet.pub.id; assign_public_ip = true; hostname_label = "hivevm" }
  metadata = merge({ user_data = base64encode(local.init) }, local.ssh != "" ? { ssh_authorized_keys = local.ssh } : {})
}

output "public_ip" { value = oci_core_instance.vm.public_ip }
output "availability_domain" { value = local.ad }
output "next_step" { value = local.pair != "" ? "Hive is installing and auto-pairing over P2P (~60s). Check Hive -> Devices." : "Standalone Hive Server is booting (~60s)." }
