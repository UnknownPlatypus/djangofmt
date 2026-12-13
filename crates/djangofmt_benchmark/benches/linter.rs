use djangofmt_benchmark::{FORMATTER_DIRECTIVE, LINT_DIRECTIVE, profile, warmup, with_directive};
use djangofmt_corpus::{ALL_TEMPLATES, DJANGO_TEMPLATE_LARGE, Template};
use djangofmt_lint::{RuleSet, Settings, check};
use djangofmt_syntax::parse;

fn main() {
    divan::main();
}

#[divan::bench(args = ALL_TEMPLATES)]
fn check_no_rules(bencher: divan::Bencher, template: &'static Template) {
    bench_check(
        bencher,
        template,
        &Settings {
            rules: RuleSet::empty(),
            ..Settings::default()
        },
    );
}

#[divan::bench(args = ALL_TEMPLATES)]
fn check_default_rules(bencher: divan::Bencher, template: &'static Template) {
    bench_check(bencher, template, &Settings::default());
}

#[divan::bench(args = ALL_TEMPLATES)]
fn check_all_rules(bencher: divan::Bencher, template: &'static Template) {
    bench_check(bencher, template, &Settings::all());
}

#[divan::bench]
fn check_formatter_directive(bencher: divan::Bencher) {
    bench_directive(bencher, FORMATTER_DIRECTIVE);
}

#[divan::bench]
fn check_lint_directive(bencher: divan::Bencher) {
    bench_directive(bencher, LINT_DIRECTIVE);
}

fn bench_directive(bencher: divan::Bencher, directive: &str) {
    let settings = Settings::default();
    let source = with_directive(&DJANGO_TEMPLATE_LARGE, directive);
    let parsed =
        parse(&source, profile(&DJANGO_TEMPLATE_LARGE).into(), &[]).expect("Parsing to succeed");

    let run = || {
        check(
            divan::black_box(&parsed),
            divan::black_box(&settings),
            divan::black_box(None),
        )
    };
    warmup(run);

    bencher
        .counter(divan::counter::BytesCount::of_str(&source))
        .bench(run);
}

fn bench_check(bencher: divan::Bencher, template: &Template, settings: &Settings) {
    let parsed = parse(template.code, profile(template).into(), &[]).expect("Parsing to succeed");

    let run = || {
        check(
            divan::black_box(&parsed),
            divan::black_box(settings),
            divan::black_box(None),
        )
    };
    warmup(run);

    bencher
        .counter(divan::counter::BytesCount::of_str(template.code))
        .bench(run);
}
