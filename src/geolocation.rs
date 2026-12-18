use crate::win32::run_hidden_powershell_encoded;

pub fn query_system_location() -> Result<(f64, f64), String> {
    let ps_cmd = "$ProgressPreference = 'SilentlyContinue'; \
        $ErrorActionPreference = 'Stop'; \
        Add-Type -AssemblyName System.Runtime.WindowsRuntime; \
        $null = [Windows.Devices.Geolocation.Geolocator, Windows.Devices.Geolocation, ContentType = WindowsRuntime]; \
        $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]; \
        $geo = New-Object Windows.Devices.Geolocation.Geolocator; \
        $op = $geo.GetGeopositionAsync(); \
        $task = $asTask.MakeGenericMethod([Windows.Devices.Geolocation.Geoposition]).Invoke($null, @($op)); \
        if (-not $task.Wait(15000)) { throw 'Geolocator timed out' }; \
        $c = $task.Result.Coordinate.Point.Position; \
        Write-Output \"$($c.Latitude),$($c.Longitude)\"";

    let stdout = run_hidden_powershell_encoded(ps_cmd, 20_000, true)
        .ok_or_else(|| "Windows Geolocator process timed out or failed to launch".to_string())?;
    parse_coordinates(&stdout)
}

pub fn parse_coordinates(stdout: &str) -> Result<(f64, f64), String> {
    for line in stdout.lines().rev() {
        let trimmed = line.trim();
        if let Some((lat_s, lon_s)) = trimmed.split_once(',') {
            if let (Ok(lat), Ok(lon)) = (lat_s.trim().parse::<f64>(), lon_s.trim().parse::<f64>()) {
                if lat.is_finite()
                    && lon.is_finite()
                    && (-90.0..=90.0).contains(&lat)
                    && (-180.0..=180.0).contains(&lon)
                {
                    return Ok((lat, lon));
                }
            }
        }
    }
    let summary = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("#< CLIXML"))
        .or_else(|| stdout.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or("empty response");
    Err(summary.chars().take(160).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinate_parser_accepts_valid_and_rejects_invalid() {
        assert_eq!(parse_coordinates("30.5384,114.3597\r\n"), Ok((30.5384, 114.3597)));
        assert_eq!(
            parse_coordinates("#< CLIXML\r\n<Objs Version=\"1.1.0.1\" />\r\n30.5384,114.3597\r\n"),
            Ok((30.5384, 114.3597))
        );
        assert!(parse_coordinates("95.0,114.0").is_err());
        assert!(parse_coordinates("Location access denied").is_err());
    }
}
