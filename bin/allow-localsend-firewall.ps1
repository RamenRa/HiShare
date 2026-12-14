$ErrorActionPreference = 'Stop'

$rules = @(
    @{ Name = 'HiShare LocalSend Discovery UDP 53317'; Protocol = 'UDP' },
    @{ Name = 'HiShare LocalSend HTTPS TCP 53317'; Protocol = 'TCP' }
)

foreach ($rule in $rules) {
    Get-NetFirewallRule -DisplayName $rule.Name -ErrorAction SilentlyContinue |
        Remove-NetFirewallRule

    New-NetFirewallRule `
        -DisplayName $rule.Name `
        -Direction Inbound `
        -Action Allow `
        -Protocol $rule.Protocol `
        -LocalPort 53317 `
        -Profile Private,Public `
        -Description 'HiShare LocalSend discovery and HTTPS transfer'
}

Write-Host 'HiShare LocalSend firewall rules are installed for UDP and TCP port 53317.'
