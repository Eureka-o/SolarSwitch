use crate::win32::run_hidden_powershell_encoded;

pub fn try_query_system_location() -> Option<(f64, f64)> {
    let ps_cmd = "Add-Type -AssemblyName System.Runtime.WindowsRuntime; \
        $null = [Windows.Devices.Geolocation.Geolocator, Windows.Devices.Geolocation, ContentType = WindowsRuntime]; \
        $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]; \
        $geo = New-Object Windows.Devices.Geolocation.Geolocator; \
        $op = $geo.GetGeopositionAsync(); \
        $task = $asTask.MakeGenericMethod([Windows.Devices.Geolocation.Geoposition]).Invoke($null, @($op)); \
        if ($task.Wait(10000)) { $c = $task.Result.Coordinate.Point.Position; Write-Output \"$($c.Latitude),$($c.Longitude)\" }";

    let stdout = run_hidden_powershell_encoded(ps_cmd, 12000, true)?;
    let trimmed = stdout.trim();
    let (lat_s, lon_s) = trimmed.split_once(',')?;
    let lat = lat_s.trim().parse::<f64>().ok()?;
    let lon = lon_s.trim().parse::<f64>().ok()?;
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Some((lat, lon))
    } else {
        None
    }
}
