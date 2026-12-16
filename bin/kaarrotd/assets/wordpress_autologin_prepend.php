<?php

if (!isset($_SERVER['KAARROT_LOGIN_USER'])) {
    return;
}

$wp_load = rtrim($_SERVER['DOCUMENT_ROOT'] ?? '', '/') . '/wp-load.php';
if (!is_file($wp_load)) {
    return;
}
require_once $wp_load;

$configured_host = wp_parse_url(home_url(), PHP_URL_HOST);
$configured_scheme = wp_parse_url(home_url(), PHP_URL_SCHEME);
$requested_scheme = is_ssl() ? 'https' : 'http';
$requested_host = wp_parse_url($requested_scheme . '://' . ($_SERVER['HTTP_HOST'] ?? ''), PHP_URL_HOST);
if (!$configured_host || strcasecmp($configured_host, (string) $requested_host) !== 0) {
    return;
}
if (!$configured_scheme || strcasecmp($configured_scheme, $requested_scheme) !== 0) {
    return;
}

$target_login = $_SERVER['KAARROT_LOGIN_USER'];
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
if ($admin) {
    wp_set_auth_cookie($admin->ID);
    wp_set_current_user($admin->ID);
    do_action('wp_login', $admin->user_login, $admin);
}
wp_safe_redirect(admin_url());
exit;
