<?php

if (!class_exists('KaarrotCapture', false)) {
    final class KaarrotCapture
    {
        const MAX_STRING = 4096;
        const MAX_ITEMS = 100;
        const MAX_DEPTH = 6;
        const MAX_FRAMES = 200;
        const MAX_FRAME_BYTES = 131072;
        const CONNECT_TIMEOUT = 0.5;
        const WRITE_TIMEOUT = 1;

        private static $frames = array();
        private static $requestId = '';
        private static $booted = false;
        private static $active = false;
        private static $capped = false;

        public static function boot()
        {
            if (self::$booted) {
                return;
            }
            self::$booted = true;

            if (PHP_SAPI === 'cli' || PHP_SAPI === 'phpdbg' || PHP_SAPI === 'embed') {
                return;
            }
            self::$active = true;

            try {
                set_error_handler(array(__CLASS__, 'onDiagnostic'));
                register_shutdown_function(array(__CLASS__, 'onShutdown'));
            } catch (Throwable $e) {
                self::$active = false;
            }
        }

        public static function dump(array $values)
        {
            try {
                if (self::$active) {
                    $where = self::callSite();
                    $encoded = array();
                    foreach ($values as $value) {
                        $encoded[] = array(
                            'type' => self::typeName($value),
                            'value' => self::encode($value, 0),
                        );
                    }
                    self::push('dump', array(
                        'file' => $where[0],
                        'line' => $where[1],
                        'values' => $encoded,
                    ));
                }
            } catch (Throwable $e) {
            }
            return count($values) > 0 ? $values[0] : null;
        }

        public static function onDiagnostic($errno, $message, $file = '', $line = 0)
        {
            try {
                if (self::$active && (error_reporting() & $errno)) {
                    self::push('log', array(
                        'level' => self::levelName($errno),
                        'message' => self::clip((string) $message),
                        'file' => self::clip((string) $file),
                        'line' => (int) $line,
                    ));
                }
            } catch (Throwable $e) {
            }
            return false;
        }

        public static function onShutdown()
        {
            try {
                if (!self::$active) {
                    return;
                }
                self::captureFatal();
                if (count(self::$frames) > 0) {
                    self::pushSummary();
                    self::ship();
                }
            } catch (Throwable $e) {
            }
        }

        private static function captureFatal()
        {
            $last = error_get_last();
            if (!is_array($last)) {
                return;
            }
            $fatal = E_ERROR | E_PARSE | E_CORE_ERROR | E_CORE_WARNING
                | E_COMPILE_ERROR | E_COMPILE_WARNING;
            $type = isset($last['type']) ? (int) $last['type'] : 0;
            if (($type & $fatal) === 0) {
                return;
            }
            self::push('log', array(
                'level' => self::levelName($type),
                'message' => self::clip(isset($last['message']) ? (string) $last['message'] : ''),
                'file' => self::clip(isset($last['file']) ? (string) $last['file'] : ''),
                'line' => isset($last['line']) ? (int) $last['line'] : 0,
                'fatal' => true,
            ));
        }

        private static function pushSummary()
        {
            $started = isset($_SERVER['REQUEST_TIME_FLOAT'])
                ? (float) $_SERVER['REQUEST_TIME_FLOAT']
                : 0.0;
            $duration = $started > 0.0 ? (microtime(true) - $started) * 1000.0 : null;

            self::push('request', array(
                'method' => self::clip(isset($_SERVER['REQUEST_METHOD']) ? (string) $_SERVER['REQUEST_METHOD'] : ''),
                'uri' => self::clip(isset($_SERVER['REQUEST_URI']) ? (string) $_SERVER['REQUEST_URI'] : ''),
                'status' => function_exists('http_response_code') ? http_response_code() : null,
                'duration_ms' => $duration === null ? null : round($duration, 2),
                'memory_peak_kb' => (int) round(memory_get_peak_usage(true) / 1024),
            ));
        }

        private static function push($category, array $payload)
        {
            if (count(self::$frames) >= self::MAX_FRAMES) {
                if (self::$capped) {
                    return;
                }
                self::$capped = true;
                $category = 'log';
                $payload = array(
                    'level' => 'warning',
                    'message' => 'Kaarrot captured ' . self::MAX_FRAMES
                        . ' entries for this request and stopped collecting.',
                    'file' => '',
                    'line' => 0,
                );
            }

            self::$frames[] = array(
                'category' => $category,
                'ts' => (int) round(microtime(true) * 1000),
                'site' => self::site(),
                'request_id' => self::requestId(),
                'payload' => $payload,
            );
        }

        private static function ship()
        {
            $endpointFile = __DIR__ . '/endpoint';
            if (!is_file($endpointFile)) {
                return;
            }
            $endpoint = @file_get_contents($endpointFile);
            if (!is_string($endpoint)) {
                return;
            }
            $endpoint = trim($endpoint);
            if ($endpoint === '') {
                return;
            }

            $errno = 0;
            $errstr = '';
            $sock = @stream_socket_client(
                'tcp://' . $endpoint,
                $errno,
                $errstr,
                self::CONNECT_TIMEOUT
            );
            if (!$sock) {
                return;
            }
            @stream_set_timeout($sock, self::WRITE_TIMEOUT);

            foreach (self::$frames as $frame) {
                $line = self::encodeFrame($frame);
                if ($line !== null) {
                    @fwrite($sock, $line . "\n");
                }
            }
            @fclose($sock);
            self::$frames = array();
        }

        private static function encodeFrame(array $frame)
        {
            $flags = JSON_UNESCAPED_SLASHES | JSON_PARTIAL_OUTPUT_ON_ERROR
                | JSON_INVALID_UTF8_SUBSTITUTE;
            $line = @json_encode($frame, $flags);
            if (!is_string($line) || $line === '') {
                return null;
            }
            if (strlen($line) <= self::MAX_FRAME_BYTES) {
                return $line;
            }
            $frame['payload'] = array(
                'level' => 'warning',
                'message' => 'Kaarrot dropped an entry larger than '
                    . self::MAX_FRAME_BYTES . ' bytes.',
                'file' => '',
                'line' => 0,
            );
            $frame['category'] = 'log';
            $line = @json_encode($frame, $flags);
            return is_string($line) && $line !== '' ? $line : null;
        }

        private static function requestId()
        {
            if (self::$requestId === '') {
                try {
                    self::$requestId = bin2hex(random_bytes(8));
                } catch (Throwable $e) {
                    self::$requestId = substr(md5(uniqid('', true)), 0, 16);
                }
            }
            return self::$requestId;
        }

        private static function site()
        {
            $host = isset($_SERVER['HTTP_HOST']) ? (string) $_SERVER['HTTP_HOST'] : '';
            if ($host === '' && isset($_SERVER['SERVER_NAME'])) {
                $host = (string) $_SERVER['SERVER_NAME'];
            }
            $colon = strrpos($host, ':');
            if ($colon !== false && strpos($host, ']') === false) {
                $host = substr($host, 0, $colon);
            }
            return substr($host, 0, 255);
        }

        private static function callSite()
        {
            $trace = debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 4);
            foreach ($trace as $entry) {
                $file = isset($entry['file']) ? (string) $entry['file'] : '';
                if ($file !== '' && $file !== __FILE__) {
                    return array(
                        self::clip($file),
                        isset($entry['line']) ? (int) $entry['line'] : 0,
                    );
                }
            }
            return array('', 0);
        }

        private static function encode($value, $depth)
        {
            if ($value === null || is_bool($value) || is_int($value)) {
                return $value;
            }
            if (is_float($value)) {
                return is_finite($value) ? $value : array('__kaarrot' => (string) $value);
            }
            if (is_string($value)) {
                return self::clipString($value);
            }
            if (is_array($value)) {
                if ($depth >= self::MAX_DEPTH) {
                    return array('__kaarrot' => 'array(' . count($value) . ') — too deep');
                }
                $out = array();
                $seen = 0;
                foreach ($value as $key => $item) {
                    if ($seen >= self::MAX_ITEMS) {
                        $out['__kaarrot'] = (count($value) - self::MAX_ITEMS) . ' more entries';
                        break;
                    }
                    $seen++;
                    $out[self::clip((string) $key)] = self::encode($item, $depth + 1);
                }
                return $out;
            }
            if (is_object($value)) {
                $class = get_class($value);
                if ($depth >= self::MAX_DEPTH) {
                    return array('__kaarrot' => $class . ' — too deep');
                }
                $props = array();
                $seen = 0;
                foreach ((array) $value as $key => $item) {
                    if ($seen >= self::MAX_ITEMS) {
                        $props['__kaarrot'] = 'more properties';
                        break;
                    }
                    $seen++;
                    $props[self::unmangle((string) $key)] = self::encode($item, $depth + 1);
                }
                return array('__class' => $class, '__props' => $props);
            }
            if (is_resource($value)) {
                return array('__kaarrot' => 'resource(' . @get_resource_type($value) . ')');
            }
            return array('__kaarrot' => gettype($value));
        }

        private static function unmangle($key)
        {
            if (strpos($key, "\0") === false) {
                return self::clip($key);
            }
            $parts = explode("\0", $key);
            $name = (string) end($parts);
            $scope = isset($parts[1]) ? (string) $parts[1] : '';
            $prefix = $scope === '*' ? 'protected:' : 'private:';
            return self::clip($prefix . $name);
        }

        private static function typeName($value)
        {
            if (is_object($value)) {
                return get_class($value);
            }
            if (is_array($value)) {
                return 'array(' . count($value) . ')';
            }
            return gettype($value);
        }

        private static function levelName($errno)
        {
            switch ($errno) {
                case E_ERROR:
                case E_CORE_ERROR:
                case E_COMPILE_ERROR:
                case E_USER_ERROR:
                case E_RECOVERABLE_ERROR:
                case E_PARSE:
                    return 'error';
                case E_WARNING:
                case E_CORE_WARNING:
                case E_COMPILE_WARNING:
                case E_USER_WARNING:
                    return 'warning';
                case E_DEPRECATED:
                case E_USER_DEPRECATED:
                    return 'deprecated';
                default:
                    return 'notice';
            }
        }

        private static function clip($value)
        {
            return strlen($value) > 1024 ? substr($value, 0, 1024) . '…' : $value;
        }

        private static function clipString($value)
        {
            if (strlen($value) <= self::MAX_STRING) {
                return $value;
            }
            return substr($value, 0, self::MAX_STRING)
                . '… (' . strlen($value) . ' bytes total)';
        }
    }
}

if (!function_exists('kaarrot_dump')) {
    function kaarrot_dump()
    {
        return KaarrotCapture::dump(func_get_args());
    }
}

KaarrotCapture::boot();
