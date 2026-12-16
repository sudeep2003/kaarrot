<?php

if (!isset($_SERVER['KAARROT_LOGIN_TOKEN'], $_SERVER['KAARROT_LOGIN_SITE'])) {
    http_response_code(404);
    exit;
}

$token = $_SERVER['KAARROT_LOGIN_TOKEN'];
$site  = $_SERVER['KAARROT_LOGIN_SITE'];

function kaarrot_redeem_login_token(string $token, string $site): ?string
{
    $endpoint_file = __DIR__ . '/wordpress-autologin-endpoint';
    if (!is_file($endpoint_file)) {
        return null;
    }
    $endpoint = trim((string) file_get_contents($endpoint_file));
    if ($endpoint === '') {
        return null;
    }

    $errno = 0;
    $errstr = '';
    $sock = @stream_socket_client("tcp://{$endpoint}", $errno, $errstr, 2.0);
    if (!$sock) {
        return null;
    }
    stream_set_timeout($sock, 2);

    $request = json_encode(['token' => $token, 'site' => $site]);
    if ($request === false) {
        fclose($sock);
        return null;
    }
    @fwrite($sock, $request . "\n");
    $line = @fgets($sock, 8192);
    fclose($sock);
    if (!is_string($line)) {
        return null;
    }

    $reply = json_decode($line, true);
    if (!is_array($reply) || ($reply['ok'] ?? false) !== true) {
        return null;
    }
    $user = $reply['user'] ?? '';
    return is_string($user) ? $user : '';
}

$target_login = kaarrot_redeem_login_token($token, $site);
if ($target_login === null) {
    header('Location: /wp-login.php', true, 302);
    exit;
}

$docroot = $_SERVER['KAARROT_LOGIN_DOCROOT'] ?? $_SERVER['DOCUMENT_ROOT'] ?? '';
$wp_load = rtrim(str_replace('\\', '/', $docroot), '/') . '/wp-load.php';
if (!is_file($wp_load)) {
    http_response_code(500);
    exit;
}
require_once $wp_load;

$configured_host   = wp_parse_url(home_url(), PHP_URL_HOST);
$configured_scheme = wp_parse_url(home_url(), PHP_URL_SCHEME);
$requested_scheme  = is_ssl() ? 'https' : 'http';
$requested_host    = wp_parse_url($requested_scheme . '://' . ($_SERVER['HTTP_HOST'] ?? ''), PHP_URL_HOST);
if (!$configured_host || strcasecmp($configured_host, (string) $requested_host) !== 0) {
    wp_safe_redirect(wp_login_url());
    exit;
}
if (!$configured_scheme || strcasecmp($configured_scheme, $requested_scheme) !== 0) {
    wp_safe_redirect(wp_login_url());
    exit;
}

$admin = $target_login !== '' ? get_user_by('login', $target_login) : false;
if ($admin && !in_array('administrator', (array) $admin->roles, true)) {
    $admin = false;
}
if (!$admin) {
    $admins = get_users([
        'role'    => 'administrator',
        'number'  => 1,
        'orderby' => 'ID',
        'order'   => 'ASC',
    ]);
    $admin = $admins[0] ?? null;
}
if (!$admin) {
    wp_safe_redirect(wp_login_url());
    exit;
}

wp_set_auth_cookie($admin->ID);
wp_set_current_user($admin->ID);
do_action('wp_login', $admin->user_login, $admin);
wp_safe_redirect(admin_url());
exit;
